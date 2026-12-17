"""Comprehensive local PDF Studio & Acrobat-style editing engine.

Provides 100% on-device Multi-Image/Scan -> PDF, Merge/Split/Rotate, Page Numbers,
Watermarks, Image & Signature Stamping, In-place Text Annotations, and Offline OCR.
"""

import base64
import datetime
import difflib
import io
import json
import re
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

from backend.config import CONVERT_DIR, find_bundled_binary, hidden_subprocess_kwargs, safe_filename, safe_resolve

try:
    import pymupdf

    PYMUPDF_AVAILABLE = True
except ImportError:
    pymupdf = None
    PYMUPDF_AVAILABLE = False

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


def _open_pymupdf_doc(pdf_bytes: bytes, password: str = "") -> Any:
    if not PYMUPDF_AVAILABLE:
        raise RuntimeError("PyMuPDF (fitz) is required for raster page rendering and text search.")
    doc = pymupdf.open(stream=pdf_bytes, filetype="pdf")
    if doc.needs_pass and not doc.authenticate(password or ""):
        doc.close()
        raise ValueError("PDF is password-protected or password is invalid.")
    return doc


def inspect_pdf(pdf_bytes: bytes, password: str = "") -> dict[str, Any]:
    """Inspect a PDF and return page count, dimensions, metadata, ToC bookmarks, encryption state, and previews."""
    if PYMUPDF_AVAILABLE:
        with pymupdf.open(stream=pdf_bytes, filetype="pdf") as doc:
            is_enc = bool(doc.is_encrypted or doc.needs_pass)
            if doc.needs_pass and not doc.authenticate(password or ""):
                return {
                    "success": True,
                    "page_count": 0,
                    "pages": [],
                    "encrypted": True,
                    "title": "",
                    "author": "",
                    "subject": "",
                    "toc": [],
                    "error": "Password required to inspect encrypted pages.",
                }
            meta = doc.metadata or {}
            pages = []
            for i in range(len(doc)):
                page = doc.load_page(i)
                text = " ".join((page.get_text("text") or "").split())[:140]
                pages.append(
                    {
                        "page": i + 1,
                        "width": round(float(page.rect.width), 1),
                        "height": round(float(page.rect.height), 1),
                        "rotation": int(page.rotation or 0),
                        "preview": text,
                    }
                )
            toc = [
                {"level": int(lvl), "title": str(title_txt), "page": max(1, int(pg))}
                for lvl, title_txt, pg in doc.get_toc(simple=True)
            ]
            return {
                "success": True,
                "page_count": len(pages),
                "pages": pages,
                "encrypted": is_enc,
                "title": str(meta.get("title", "") or ""),
                "author": str(meta.get("author", "") or ""),
                "subject": str(meta.get("subject", "") or ""),
                "toc": toc,
            }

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
                "toc": [],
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
        "toc": [],
    }


def render_pdf_page(
    pdf_bytes: bytes,
    page_num: int = 1,
    zoom: float = 1.4,
    password: str = "",
) -> dict[str, Any]:
    """Render a single PDF page to a high-DPI PNG data URL using PyMuPDF."""
    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        total = len(doc)
        if total == 0:
            raise ValueError("PDF contains zero pages.")
        idx = max(0, min(total - 1, int(page_num) - 1))
        scale = max(0.25, min(3.0, float(zoom)))
        page = doc.load_page(idx)
        pix = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale), alpha=False)
        b64 = base64.b64encode(pix.tobytes("png")).decode("ascii")
        return {
            "success": True,
            "page": idx + 1,
            "page_count": total,
            "width": round(float(page.rect.width), 1),
            "height": round(float(page.rect.height), 1),
            "image": f"data:image/png;base64,{b64}",
        }


def render_pdf_thumbnails(
    pdf_bytes: bytes,
    max_pages: int = 40,
    password: str = "",
) -> dict[str, Any]:
    """Render lightweight PNG thumbnails for the PDF page cards and outline drawer."""
    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        total = len(doc)
        limit = min(total, max(1, int(max_pages)))
        thumbs = []
        mat = pymupdf.Matrix(0.28, 0.28)
        for idx in range(limit):
            page = doc.load_page(idx)
            pix = page.get_pixmap(matrix=mat, alpha=False)
            b64 = base64.b64encode(pix.tobytes("png")).decode("ascii")
            thumbs.append({"page": idx + 1, "image": f"data:image/png;base64,{b64}"})
        return {"success": True, "page_count": total, "thumbnails": thumbs}


def search_pdf_text(
    pdf_bytes: bytes,
    query: str,
    password: str = "",
    max_hits: int = 60,
) -> dict[str, Any]:
    """Search PDF text across pages returning page numbers, snippets, and normalized % bounding boxes."""
    cleaned = (query or "").strip()
    if not cleaned:
        return {"success": True, "query": "", "matches": []}

    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        matches: list[dict[str, Any]] = []
        q_lower = cleaned.lower()
        for idx in range(len(doc)):
            if len(matches) >= max_hits:
                break
            page = doc.load_page(idx)
            pw = max(float(page.rect.width), 1.0)
            ph = max(float(page.rect.height), 1.0)
            rects = page.search_for(cleaned)
            page_text = " ".join((page.get_text("text") or "").split())
            pos = page_text.lower().find(q_lower)
            if pos >= 0:
                lo = max(0, pos - 24)
                hi = min(len(page_text), pos + len(cleaned) + 36)
                snippet = page_text[lo:hi]
            else:
                snippet = page_text[:64]

            for r in rects:
                if len(matches) >= max_hits:
                    break
                matches.append(
                    {
                        "page": idx + 1,
                        "x_pct": round((r.x0 / pw) * 100.0, 2),
                        "y_pct": round((r.y0 / ph) * 100.0, 2),
                        "w_pct": round(((r.x1 - r.x0) / pw) * 100.0, 2),
                        "h_pct": round(((r.y1 - r.y0) / ph) * 100.0, 2),
                        "snippet": snippet,
                    }
                )
        return {"success": True, "query": cleaned, "matches": matches}


def compress_pdf(
    pdf_bytes: bytes,
    source_name: str,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Optimize and compress PDF via full garbage-collected stream rewrite using PyMuPDF."""
    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    default_stem = f"{Path(safe_filename(source_name)).stem}_compressed"
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)

    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        page_count = len(doc)
        out_bytes = doc.tobytes(garbage=4, deflate=True, clean=True)

    dest.write_bytes(out_bytes)
    return {
        "success": True,
        "filename": filename,
        "pages": page_count,
        "original_bytes": len(pdf_bytes),
        "compressed_bytes": len(out_bytes),
    }


def _widget_kind_name(widget: Any) -> str:
    ft = int(getattr(widget, "field_type", 0) or 0)
    if ft == pymupdf.PDF_WIDGET_TYPE_CHECKBOX:
        return "checkbox"
    if ft == pymupdf.PDF_WIDGET_TYPE_RADIOBUTTON:
        return "radio"
    if ft in (pymupdf.PDF_WIDGET_TYPE_COMBOBOX, pymupdf.PDF_WIDGET_TYPE_LISTBOX):
        return "choice"
    if ft == pymupdf.PDF_WIDGET_TYPE_SIGNATURE:
        return "signature"
    return "text"


def compare_pdfs(
    left_bytes: bytes,
    right_bytes: bytes,
    left_name: str = "Document_A.pdf",
    right_name: str = "Document_B.pdf",
    password_left: str = "",
    password_right: str = "",
    max_pages: int = 20,
) -> dict[str, Any]:
    """Compare two PDFs page-by-page (unified text diff + side-by-side PNG previews)."""
    with _open_pymupdf_doc(left_bytes, password=password_left) as doc_a, _open_pymupdf_doc(
        right_bytes, password=password_right
    ) as doc_b:
        left_count = len(doc_a)
        right_count = len(doc_b)
        total = min(max(left_count, right_count), max(1, int(max_pages)))
        mat = pymupdf.Matrix(0.72, 0.72)

        pages_out: list[dict[str, Any]] = []
        changed_pages = 0
        identical_pages = 0

        for idx in range(total):
            has_a = idx < left_count
            has_b = idx < right_count
            lines_a: list[str] = []
            lines_b: list[str] = []
            img_a_b64 = ""
            img_b_b64 = ""
            raw_png_a = b""
            raw_png_b = b""

            if has_a:
                pg_a = doc_a.load_page(idx)
                lines_a = [ln.strip() for ln in (pg_a.get_text("text") or "").splitlines() if ln.strip()]
                raw_png_a = pg_a.get_pixmap(matrix=mat, alpha=False).tobytes("png")
                img_a_b64 = f"data:image/png;base64,{base64.b64encode(raw_png_a).decode('ascii')}"
            if has_b:
                pg_b = doc_b.load_page(idx)
                lines_b = [ln.strip() for ln in (pg_b.get_text("text") or "").splitlines() if ln.strip()]
                raw_png_b = pg_b.get_pixmap(matrix=mat, alpha=False).tobytes("png")
                img_b_b64 = f"data:image/png;base64,{base64.b64encode(raw_png_b).decode('ascii')}"

            diff_raw = list(
                difflib.unified_diff(
                    lines_a,
                    lines_b,
                    fromfile=left_name,
                    tofile=right_name,
                    lineterm="",
                    n=1,
                )
            )
            diff_lines = [d for d in diff_raw if not d.startswith(("---", "+++", "@@"))][:60]
            added_cnt = sum(1 for d in diff_lines if d.startswith("+"))
            removed_cnt = sum(1 for d in diff_lines if d.startswith("-"))
            visual_diff = raw_png_a != raw_png_b
            identical = has_a and has_b and added_cnt == 0 and removed_cnt == 0 and not visual_diff
            if identical:
                identical_pages += 1
            else:
                changed_pages += 1

            pages_out.append(
                {
                    "page": idx + 1,
                    "identical": identical,
                    "added": added_cnt,
                    "removed": removed_cnt,
                    "diff_lines": diff_lines,
                    "left_image": img_a_b64,
                    "right_image": img_b_b64,
                }
            )

        return {
            "success": True,
            "left_name": left_name,
            "right_name": right_name,
            "left_pages": left_count,
            "right_pages": right_count,
            "changed_pages": changed_pages,
            "identical_pages": identical_pages,
            "pages": pages_out,
        }


def inspect_pdf_forms(pdf_bytes: bytes, password: str = "") -> dict[str, Any]:
    """Inspect all AcroForm widgets (text, checkbox, radio, choice, signature) across pages."""
    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        fields: list[dict[str, Any]] = []
        for idx in range(len(doc)):
            page = doc.load_page(idx)
            pw = max(float(page.rect.width), 1.0)
            ph = max(float(page.rect.height), 1.0)
            for w in page.widgets() or []:
                r = w.rect
                kind_name = _widget_kind_name(w)
                raw_val = w.field_value
                if kind_name == "checkbox":
                    val_str = (
                        "true"
                        if (raw_val is True or str(raw_val or "").strip().lower() in ("true", "yes", "on", "1"))
                        else "false"
                    )
                elif isinstance(raw_val, bool):
                    val_str = "true" if raw_val else "false"
                else:
                    val_str = str(raw_val or "")
                choices = [str(c) for c in (getattr(w, "choice_values", None) or [])]
                fields.append(
                    {
                        "name": str(w.field_name or f"field_{idx + 1}_{len(fields) + 1}"),
                        "field_type": kind_name,
                        "value": val_str,
                        "page": idx + 1,
                        "x_pct": round((r.x0 / pw) * 100.0, 2),
                        "y_pct": round((r.y0 / ph) * 100.0, 2),
                        "w_pct": round(((r.x1 - r.x0) / pw) * 100.0, 2),
                        "h_pct": round(((r.y1 - r.y0) / ph) * 100.0, 2),
                        "options": choices,
                    }
                )
        return {"success": True, "page_count": len(doc), "fields": fields}


def apply_pdf_form_ops(
    pdf_bytes: bytes,
    source_name: str,
    fill_values_json: str = "{}",
    new_fields_json: str = "[]",
    flatten: bool = False,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Fill existing AcroForm widgets, author new interactive fields, and optionally flatten."""
    fill_values = json.loads(fill_values_json or "{}")
    if not isinstance(fill_values, dict):
        fill_values = {}
    new_fields = json.loads(new_fields_json or "[]")
    if not isinstance(new_fields, list):
        new_fields = []
    if not fill_values and not new_fields and not flatten:
        raise ValueError("Provide field values to fill or add at least one new form field.")

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    default_stem = f"{Path(safe_filename(source_name)).stem}_form"
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)

    updated = 0
    added = 0
    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        total = len(doc)
        if fill_values:
            for idx in range(total):
                page = doc.load_page(idx)
                for w in page.widgets() or []:
                    fname = str(w.field_name or "")
                    if fname in fill_values:
                        raw_v = fill_values[fname]
                        if _widget_kind_name(w) == "checkbox":
                            checked = str(raw_v).strip().lower() in ("true", "1", "yes", "on")
                            w.field_value = checked
                        else:
                            w.field_value = str(raw_v if raw_v is not None else "")
                        w.update()
                        updated += 1

        for nf in new_fields:
            pg = max(1, min(total, int(nf.get("page", 1))))
            page = doc.load_page(pg - 1)
            pw = float(page.rect.width)
            ph = float(page.rect.height)
            kind = str(nf.get("kind", "text")).strip().lower()
            name = str(nf.get("name", "") or f"field_{pg}_{added + 1}").strip()
            x_pct = max(0.0, min(94.0, float(nf.get("x_pct", 12.0))))
            y_pct = max(0.0, min(94.0, float(nf.get("y_pct", 20.0))))
            default_w = 4.0 if kind == "checkbox" else 28.0
            default_h = 3.2 if kind == "checkbox" else 4.5
            w_pct = max(2.0, min(90.0, float(nf.get("w_pct", default_w))))
            h_pct = max(2.0, min(40.0, float(nf.get("h_pct", default_h))))
            val = str(nf.get("value", "") or "")

            widget = pymupdf.Widget()
            widget.field_name = name
            widget.rect = pymupdf.Rect(
                (x_pct / 100.0) * pw,
                (y_pct / 100.0) * ph,
                ((x_pct + w_pct) / 100.0) * pw,
                ((y_pct + h_pct) / 100.0) * ph,
            )
            widget.border_color = (0.18, 0.42, 0.88)
            widget.border_width = 1.0
            widget.fill_color = (0.95, 0.97, 1.0)
            if kind == "checkbox":
                widget.field_type = pymupdf.PDF_WIDGET_TYPE_CHECKBOX
                widget.field_value = val.strip().lower() in ("true", "1", "yes", "on")
            else:
                widget.field_type = pymupdf.PDF_WIDGET_TYPE_TEXT
                widget.text_fontsize = 11
                widget.field_value = val
            page.add_widget(widget)
            added += 1

        if flatten:
            doc.bake()

        out_bytes = doc.tobytes(garbage=3, deflate=True)

    dest.write_bytes(out_bytes)
    return {
        "success": True,
        "filename": filename,
        "pages": total,
        "fields_updated": updated,
        "fields_added": added,
    }


def _generate_local_signer_identity(common_name: str) -> tuple[Any, Any]:
    """Generate an in-memory RSA-2048 X.509 self-signed certificate for local signing."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes
    from cryptography.hazmat.primitives.asymmetric import rsa
    from cryptography.x509.oid import NameOID

    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    now = datetime.datetime.now(datetime.timezone.utc)
    cn = (common_name or "FastMojo Local Signer").strip()[:64]
    subject = issuer = x509.Name(
        [
            x509.NameAttribute(NameOID.COMMON_NAME, cn),
            x509.NameAttribute(NameOID.ORGANIZATION_NAME, "FastMojoApp Local Studio"),
        ]
    )
    cert = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(issuer)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=3650))
        .sign(key, hashes.SHA256())
    )
    return key, cert


def _pdf_escape_str(value: str) -> str:
    cleaned = (value or "").encode("latin-1", "replace").decode("latin-1")
    return cleaned.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")


def sign_pdf_with_certificate(
    pdf_bytes: bytes,
    source_name: str,
    pfx_bytes: Optional[bytes] = None,
    pfx_password: str = "",
    signer_name: str = "FastMojo Signer",
    reason: str = "Approved",
    location: str = "Local Device",
    page_num: int = 1,
    x_pct: float = 60.0,
    y_pct: float = 80.0,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Digitally sign a PDF using PKCS#12 (.pfx/.p12) or generated local X.509 cert via ISO 32000 ByteRange."""
    from cryptography.hazmat.primitives import hashes
    from cryptography.hazmat.primitives.serialization import Encoding, pkcs12
    from cryptography.hazmat.primitives.serialization.pkcs7 import (
        PKCS7Options,
        PKCS7SignatureBuilder,
    )
    from cryptography.x509.oid import NameOID

    if pfx_bytes:
        pwd_bytes = pfx_password.encode("utf-8") if pfx_password else None
        private_key, cert, _extra = pkcs12.load_key_and_certificates(pfx_bytes, pwd_bytes)
        if private_key is None or cert is None:
            raise ValueError("PKCS#12 file does not contain both a private key and certificate.")
        cn_attrs = cert.subject.get_attributes_for_oid(NameOID.COMMON_NAME)
        resolved_cn = str(cn_attrs[0].value) if cn_attrs else (signer_name or "Certificate Signer")
    else:
        resolved_cn = (signer_name or "FastMojo Local Signer").strip()
        private_key, cert = _generate_local_signer_identity(resolved_cn)

    now_utc = datetime.datetime.now(datetime.timezone.utc)
    pdf_date = now_utc.strftime("D:%Y%m%d%H%M%S+00'00'")
    display_date = now_utc.strftime("%Y-%m-%d %H:%M UTC")

    # 1. Stamp visible certificate seal on target page via PyMuPDF
    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        total = len(doc)
        pg = max(1, min(total, int(page_num)))
        page = doc.load_page(pg - 1)
        pw = float(page.rect.width)
        ph = float(page.rect.height)
        rx = max(12.0, min(pw - 180.0, (float(x_pct) / 100.0) * pw))
        ry = max(12.0, min(ph - 58.0, (float(y_pct) / 100.0) * ph))
        seal_rect = pymupdf.Rect(rx, ry, rx + 172.0, ry + 50.0)
        page.draw_rect(seal_rect, color=(0.15, 0.39, 0.92), fill=(0.95, 0.97, 1.0), width=1.1)
        page.insert_text(
            pymupdf.Point(rx + 7, ry + 14),
            f"Digitally signed: {resolved_cn[:24]}",
            fontsize=8.2,
            color=(0.07, 0.14, 0.34),
        )
        page.insert_text(
            pymupdf.Point(rx + 7, ry + 27),
            f"Reason: {(reason or 'Approved')[:28]}",
            fontsize=7.3,
            color=(0.24, 0.30, 0.42),
        )
        page.insert_text(
            pymupdf.Point(rx + 7, ry + 39),
            f"Date: {display_date}",
            fontsize=7.0,
            color=(0.35, 0.41, 0.52),
        )
        base_bytes = doc.tobytes(garbage=2, deflate=True)
        root_xref = doc.pdf_catalog()
        next_obj = doc.xref_length()

    # 2. Append ISO 32000 /Type /Sig incremental update with fixed-width /ByteRange + /Contents
    m_xref = re.search(rb"startxref\s+(\d+)\s+%%EOF", base_bytes[-128:])
    prev_xref = int(m_xref.group(1)) if m_xref else 0

    sig_obj = next_obj
    field_obj = next_obj + 1
    root_obj = root_xref

    hex_len = 16384
    contents_placeholder = "0" * hex_len
    br_placeholder = "0 0000000000 0000000000 0000000000"

    sig_dict_bytes = (
        f"\n{sig_obj} 0 obj\n"
        f"<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached "
        f"/ByteRange [{br_placeholder}] "
        f"/Contents <{contents_placeholder}> "
        f"/Name ({_pdf_escape_str(resolved_cn)}) "
        f"/Reason ({_pdf_escape_str(reason)}) "
        f"/Location ({_pdf_escape_str(location)}) "
        f"/M ({pdf_date}) >>\nendobj\n"
    ).encode("ascii")

    field_dict_bytes = (
        f"{field_obj} 0 obj\n"
        f"<< /Type /Annot /Subtype /Widget /FT /Sig "
        f"/T (FastMojoCertSig_{sig_obj}) "
        f"/F 132 /Rect [0 0 0 0] /V {sig_obj} 0 R >>\nendobj\n"
    ).encode("ascii")

    # Preserve existing Root keys cleanly by reading Pages ref from base_bytes via PyMuPDF/pypdf
    reader = PdfReader(io.BytesIO(base_bytes))
    pages_ref = reader.trailer["/Root"].raw_get("/Pages")
    pages_id = getattr(pages_ref, "idnum", 2)
    root_dict_bytes = (
        f"{root_obj} 0 obj\n"
        f"<< /Type /Catalog /Pages {pages_id} 0 R "
        f"/AcroForm << /Fields [{field_obj} 0 R] /SigFlags 3 >> >>\nendobj\n"
    ).encode("ascii")

    body_start = len(base_bytes)
    sig_offset = body_start + 1  # skip leading \n
    field_offset = body_start + len(sig_dict_bytes)
    root_offset = field_offset + len(field_dict_bytes)

    incr_body = sig_dict_bytes + field_dict_bytes + root_dict_bytes
    xref_offset = body_start + len(incr_body)
    total_size = max(root_obj + 1, field_obj + 1)

    xref_section = (
        f"xref\n"
        f"{root_obj} 1\n{root_offset:010d} 00000 n \n"
        f"{sig_obj} 2\n{sig_offset:010d} 00000 n \n{field_offset:010d} 00000 n \n"
        f"trailer\n<< /Size {total_size} /Root {root_obj} 0 R /Prev {prev_xref} >>\n"
        f"startxref\n{xref_offset}\n%%EOF\n"
    ).encode("ascii")

    draft = bytearray(base_bytes + incr_body + xref_section)

    contents_key = b"/Contents <"
    c_key_idx = draft.find(contents_key, body_start)
    contents_start = c_key_idx + len(b"/Contents ")
    contents_end = contents_start + 1 + hex_len + 1  # includes '<' and '>'

    br_values = f"0 {contents_start:010d} {contents_end:010d} {len(draft) - contents_end:010d}".encode("ascii")
    br_key = b"/ByteRange [" + br_placeholder.encode("ascii") + b"]"
    br_pos = draft.find(br_key, body_start)
    draft[br_pos : br_pos + len(br_key)] = b"/ByteRange [" + br_values + b"]"

    signed_data = bytes(draft[:contents_start]) + bytes(draft[contents_end:])
    pkcs7_der = (
        PKCS7SignatureBuilder()
        .set_data(signed_data)
        .add_signer(cert, private_key, hashes.SHA256())
        .sign(Encoding.DER, [PKCS7Options.DetachedSignature])
    )
    sig_hex = pkcs7_der.hex().upper()
    if len(sig_hex) > hex_len:
        raise ValueError("PKCS#7 signature exceeded reserved PDF buffer.")
    padded_hex = sig_hex.ljust(hex_len, "0").encode("ascii")
    draft[contents_start + 1 : contents_end - 1] = padded_hex

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    default_stem = f"{Path(safe_filename(source_name)).stem}_cert_signed"
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)
    dest.write_bytes(bytes(draft))

    return {
        "success": True,
        "filename": filename,
        "signer": resolved_cn,
        "reason": reason,
        "signed_at": display_date,
        "pages": total,
    }


def inspect_pdf_signatures(pdf_bytes: bytes, password: str = "") -> dict[str, Any]:
    """Inspect digital signature fields (/FT /Sig) and validate ByteRange integrity."""
    from cryptography.hazmat.primitives.serialization import pkcs7
    from cryptography.x509.oid import NameOID

    reader = _open_pdf_reader(pdf_bytes, password=password)
    root = reader.trailer.get("/Root")
    acro = root.get("/AcroForm") if root else None
    fields = acro.get("/Fields", []) if acro else []

    sigs: list[dict[str, Any]] = []
    for f_ref in fields:
        f_obj = f_ref.get_object()
        if str(f_obj.get("/FT", "")) != "/Sig":
            continue
        v_ref = f_obj.get("/V")
        if not v_ref:
            continue
        v = v_ref.get_object()
        br = [int(x) for x in v.get("/ByteRange", [])]
        raw_contents = v.get("/Contents", b"")
        if isinstance(raw_contents, str):
            der = raw_contents.encode("latin-1")
        else:
            der = bytes(raw_contents)
        der_trimmed = der.rstrip(b"\x00")
        cert_cn = str(v.get("/Name", "") or "")
        intact = len(br) == 4 and (br[2] + br[3] == len(pdf_bytes))
        valid_pkcs7 = False
        if der_trimmed:
            try:
                certs = pkcs7.load_der_pkcs7_certificates(der_trimmed)
                if certs:
                    valid_pkcs7 = True
                    attrs = certs[0].subject.get_attributes_for_oid(NameOID.COMMON_NAME)
                    if attrs:
                        cert_cn = str(attrs[0].value)
            except Exception:
                valid_pkcs7 = False
        sigs.append(
            {
                "field": str(f_obj.get("/T", "Signature")),
                "signer": cert_cn,
                "reason": str(v.get("/Reason", "") or ""),
                "location": str(v.get("/Location", "") or ""),
                "signed_at": str(v.get("/M", "") or ""),
                "intact": intact and valid_pkcs7,
            }
        )
    return {"success": True, "signatures": sigs, "count": len(sigs)}


def _audit_pymupdf_standards(doc: Any) -> dict[str, Any]:
    js_count = 0
    for idx in range(len(doc)):
        page = doc.load_page(idx)
        for w in page.widgets() or []:
            if any(
                getattr(w, attr, None)
                for attr in ("script", "script_stroke", "script_calc", "script_format", "script_change")
            ):
                js_count += 1
    embedded_files = doc.embfile_count()
    fonts_total = 0
    for idx in range(len(doc)):
        fonts_total += len(doc.get_page_fonts(idx))
    meta = doc.metadata or {}
    has_title = bool(str(meta.get("title", "") or "").strip())
    has_xmp = bool((doc.get_xml_metadata() or "").strip())
    is_enc = bool(doc.is_encrypted)
    compliant = (not is_enc) and js_count == 0 and embedded_files == 0 and has_title and has_xmp
    return {
        "encryption_free": not is_enc,
        "js_free": js_count == 0,
        "js_count": js_count,
        "attachments_free": embedded_files == 0,
        "embedded_files": embedded_files,
        "has_title": has_title,
        "has_xmp": has_xmp,
        "fonts_detected": fonts_total,
        "compliant": compliant,
    }


def apply_pdf_standards(
    pdf_bytes: bytes,
    source_name: str,
    fix_issues: bool = True,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Audit PDF/A archival readiness and optionally strip JS/attachments + inject PDF/A XMP metadata."""
    with _open_pymupdf_doc(pdf_bytes, password=password) as doc:
        before = _audit_pymupdf_standards(doc)
        if not fix_issues:
            return {"success": True, "fixed": False, "before": before, "after": before, "filename": None}

        # Strip widget scripts and embedded files for archival compliance
        for idx in range(len(doc)):
            page = doc.load_page(idx)
            for w in page.widgets() or []:
                for attr in ("script", "script_stroke", "script_calc", "script_format", "script_change"):
                    if getattr(w, attr, None):
                        setattr(w, attr, None)
                w.update()
        for ename in list(doc.embfile_names()):
            doc.embfile_del(ename)

        meta = doc.metadata or {}
        title_val = str(meta.get("title", "") or "").strip() or Path(safe_filename(source_name)).stem
        doc.set_metadata(
            {
                "title": title_val,
                "author": str(meta.get("author", "") or "FastMojo Studio"),
                "subject": str(meta.get("subject", "") or "PDF/A Archival"),
                "producer": "FastMojo PDF/A Sanitizer",
            }
        )
        xmp_xml = (
            '<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>'
            '<x:xmpmeta xmlns:x="adobe:ns:meta/">'
            '<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
            '<rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/">'
            "<pdfaid:part>1</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
            "</rdf:Description>"
            "</rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
        )
        doc.set_xml_metadata(xmp_xml)
        out_bytes = doc.tobytes(garbage=4, deflate=True, clean=True)

    with _open_pymupdf_doc(out_bytes) as check_doc:
        after = _audit_pymupdf_standards(check_doc)

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    default_stem = f"{Path(safe_filename(source_name)).stem}_pdfa"
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)
    dest.write_bytes(out_bytes)

    return {"success": True, "fixed": True, "filename": filename, "before": before, "after": after}


def run_guided_pdf_pipeline(
    pdf_bytes: bytes,
    source_name: str,
    steps_json: str,
    password: str = "",
    output_name: str = "",
) -> dict[str, Any]:
    """Run an ordered multi-step guided PDF action pipeline (stamp, page_numbers, standards, compress, encrypt)."""
    steps = json.loads(steps_json or "[]")
    if not isinstance(steps, list) or not steps:
        raise ValueError("Select at least one guided action step.")

    working = pdf_bytes
    cur_pwd = password
    log: list[str] = []

    for step in steps:
        op = str(step.get("op", "")).strip().lower()
        if op == "stamp":
            lbl = str(step.get("text", "CONFIDENTIAL") or "CONFIDENTIAL")
            col = str(step.get("color", "#dc2626") or "#dc2626")
            item = [{"kind": "stamp", "page": 1, "x_pct": 64, "y_pct": 6, "w_pct": 28, "h_pct": 7, "color": col, "text": lbl}]
            res = apply_pdf_markup(working, source_name, json.dumps(item), password=cur_pwd, output_name="_tmp_pipe_stamp")
            tmp_path = safe_resolve(CONVERT_DIR, res["filename"])
            working = tmp_path.read_bytes()
            tmp_path.unlink(missing_ok=True)
            cur_pwd = ""
            log.append(f"Stamped '{lbl}'")
        elif op == "page_numbers":
            res = add_page_numbers_and_watermark(
                working,
                source_name=source_name,
                position=str(step.get("position", "bottom-center")),
                template=str(step.get("template", "Page {n} of {total}")),
                watermark=str(step.get("watermark", "")),
                output_name="_tmp_pipe_num",
            )
            tmp_path = safe_resolve(CONVERT_DIR, res["filename"])
            working = tmp_path.read_bytes()
            tmp_path.unlink(missing_ok=True)
            log.append("Added page numbers")
        elif op == "standards":
            res = apply_pdf_standards(working, source_name, fix_issues=True, password=cur_pwd, output_name="_tmp_pipe_pdfa")
            tmp_path = safe_resolve(CONVERT_DIR, res["filename"])
            working = tmp_path.read_bytes()
            tmp_path.unlink(missing_ok=True)
            cur_pwd = ""
            log.append("Applied PDF/A archival cleanup")
        elif op == "compress":
            res = compress_pdf(working, source_name, password=cur_pwd, output_name="_tmp_pipe_comp")
            tmp_path = safe_resolve(CONVERT_DIR, res["filename"])
            working = tmp_path.read_bytes()
            tmp_path.unlink(missing_ok=True)
            log.append("Compressed & garbage-collected")
        elif op == "encrypt":
            new_pwd = str(step.get("password", "") or "").strip()
            if new_pwd:
                res = update_pdf_security_and_meta(
                    working,
                    source_name,
                    current_password=cur_pwd,
                    new_password=new_pwd,
                    clean_rewrite=True,
                    output_name="_tmp_pipe_enc",
                )
                tmp_path = safe_resolve(CONVERT_DIR, res["filename"])
                working = tmp_path.read_bytes()
                tmp_path.unlink(missing_ok=True)
                cur_pwd = new_pwd
                log.append("Encrypted with AES-256")

    if not log:
        raise ValueError("No valid pipeline operations were executed.")

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    default_stem = f"{Path(safe_filename(source_name)).stem}_guided"
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)
    dest.write_bytes(working)
    return {"success": True, "filename": filename, "steps_applied": log}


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

        tess_bin = find_bundled_binary("tesseract")
        if tess_bin:
            res = subprocess.run(
                [tess_bin, str(tmp_path), "stdout", "--psm", "6"],
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
                **hidden_subprocess_kwargs(),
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
                **hidden_subprocess_kwargs(),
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
    """Render highlights, structural PyMuPDF redactions, sticky comments, and stamps onto PDF pages."""
    items = json.loads(items_json or "[]")
    if not isinstance(items, list) or not items:
        raise ValueError("Add at least one highlight, redaction, comment, or stamp first.")

    redactions = [it for it in items if str(it.get("kind", "")).strip().lower() == "redact"]
    non_redactions = [it for it in items if str(it.get("kind", "")).strip().lower() != "redact"]

    working_bytes = pdf_bytes
    redacted_pages: set[int] = set()
    if redactions and PYMUPDF_AVAILABLE:
        with _open_pymupdf_doc(working_bytes, password=password) as doc:
            total = len(doc)
            by_redact_pg: dict[int, list[dict[str, Any]]] = {}
            for item in redactions:
                pg = max(1, min(total, int(item.get("page", 1))))
                by_redact_pg.setdefault(pg, []).append(item)
            for pg, r_items in by_redact_pg.items():
                page = doc.load_page(pg - 1)
                pw = float(page.rect.width)
                ph = float(page.rect.height)
                for item in r_items:
                    x_pct = max(0.0, min(95.0, float(item.get("x_pct", 10.0))))
                    y_pct = max(0.0, min(95.0, float(item.get("y_pct", 15.0))))
                    w_pct = max(2.0, min(98.0, float(item.get("w_pct", 35.0))))
                    h_pct = max(1.5, min(80.0, float(item.get("h_pct", 6.0))))
                    r = pymupdf.Rect(
                        (x_pct / 100.0) * pw,
                        (y_pct / 100.0) * ph,
                        ((x_pct + w_pct) / 100.0) * pw,
                        ((y_pct + h_pct) / 100.0) * ph,
                    )
                    page.add_redact_annot(r, fill=(0, 0, 0))
                page.apply_redactions()
                redacted_pages.add(pg)
            working_bytes = doc.tobytes(garbage=3, deflate=True)

        if not non_redactions:
            CONVERT_DIR.mkdir(parents=True, exist_ok=True)
            default_stem = f"{Path(safe_filename(source_name)).stem}_markup"
            stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
            filename = f"{stem}.pdf"
            dest = safe_resolve(CONVERT_DIR, filename)
            dest.write_bytes(working_bytes)
            return {"success": True, "filename": filename, "pages_stamped": len(redacted_pages)}

    # After structural redactions are saved into working_bytes (unlocked if encrypted),
    # if password had decrypted working_bytes in PyMuPDF above, don't fail if unencrypted now.
    active_pwd = "" if (redactions and PYMUPDF_AVAILABLE) else password
    reader = _open_pdf_reader(working_bytes, password=active_pwd)
    overlay_source = items if not (redactions and PYMUPDF_AVAILABLE) else non_redactions

    by_page: dict[int, list[dict[str, Any]]] = {}
    for item in overlay_source:
        pg = max(1, min(len(reader.pages), int(item.get("page", 1))))
        by_page.setdefault(pg, []).append(item)

    writer = PdfWriter()
    pages_marked = len(redacted_pages)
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
        if idx not in redacted_pages:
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
    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    default_stem = f"{Path(safe_filename(source_name)).stem}_secured"
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)
    pwd = (new_password or "").strip()

    if PYMUPDF_AVAILABLE:
        with _open_pymupdf_doc(pdf_bytes, password=current_password) as doc:
            existing = doc.metadata or {}
            doc.set_metadata(
                {
                    "title": title if title.strip() else str(existing.get("title", "") or ""),
                    "author": author if author.strip() else str(existing.get("author", "") or ""),
                    "subject": subject if subject.strip() else str(existing.get("subject", "") or ""),
                    "producer": "FastMojo File & PDF Studio",
                }
            )
            save_kwargs: dict[str, Any] = {
                "garbage": 4 if clean_rewrite else 0,
                "deflate": True,
                "clean": bool(clean_rewrite),
            }
            if pwd and not remove_password:
                save_kwargs["encryption"] = pymupdf.PDF_ENCRYPT_AES_256
                save_kwargs["user_pw"] = pwd
                save_kwargs["owner_pw"] = pwd
            out_bytes = doc.tobytes(**save_kwargs)
            page_count = len(doc)
        dest.write_bytes(out_bytes)
        return {"success": True, "filename": filename, "pages": page_count}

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

    if pwd and not remove_password:
        writer.encrypt(pwd, algorithm="AES-256")

    saved_name = _save_pdf_writer(writer, output_name, default_stem)
    return {"success": True, "filename": saved_name, "pages": len(reader.pages)}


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
