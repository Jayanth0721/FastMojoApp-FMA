"""Pure PDF/OCR/image helper functions and limits shared by ``pdf_studio``."""

import base64
import io
import re
import uuid
from pathlib import Path
from typing import Any, Optional

from PIL import Image, ImageEnhance, ImageOps
from pypdf import PdfReader, PdfWriter
from reportlab.lib.pagesizes import A4, letter as LETTER

from backend.config import CONVERT_DIR, safe_filename, safe_resolve

try:
    import pymupdf

    PYMUPDF_AVAILABLE = True
except ImportError:
    pymupdf = None
    PYMUPDF_AVAILABLE = False

MAX_MARKUP_ITEMS = 500
MAX_CARDS_COUNT = 500
MAX_NEW_FORM_FIELDS = 64
MAX_PIPELINE_STEPS = 32


def _save_pdf_writer(writer: PdfWriter, output_name: str, default_stem: str) -> str:
    """Persist a ``PdfWriter`` atomically via temp file into ``CONVERT_DIR`` and return the saved filename."""
    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    filename = f"{stem}.pdf"
    dest = safe_resolve(CONVERT_DIR, filename)
    tmp_dest = dest.with_suffix(".pdf.tmp")
    with open(tmp_dest, "wb") as fh:
        writer.write(fh)
        fh.flush()
    tmp_dest.replace(dest)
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


def _preprocess_ocr_image(
    img: Image.Image,
    auto_rotate: bool = True,
    denoise: bool = True,
    binarize: bool = False,
) -> Image.Image:
    """Pre-clean scan image before OCR: EXIF auto-rotate, grayscale, autocontrast, denoise, optional binarize."""
    from PIL import ImageFilter

    work = ImageOps.exif_transpose(img) if auto_rotate else img
    gray = ImageOps.grayscale(work)
    gray = ImageOps.autocontrast(gray, cutoff=2)
    if denoise:
        gray = gray.filter(ImageFilter.MedianFilter(size=3))
    gray = ImageEnhance.Contrast(gray).enhance(1.5)
    gray = ImageEnhance.Sharpness(gray).enhance(1.3)
    if binarize:
        gray = gray.point(lambda p: 255 if p > 175 else 0)
    return gray.convert("RGB")


def _flag_ocr_suspect_words(text: str) -> list[dict[str, Any]]:
    """Heuristic confidence scorer returning words with ``suspect`` flags for verification review."""
    tokens = re.findall(r"\S+", text or "")
    results: list[dict[str, Any]] = []
    for tok in tokens[:400]:
        cleaned = tok.strip(".,;:!?()[]{}\"'")
        has_alpha = any(ch.isalpha() for ch in cleaned)
        has_digit = any(ch.isdigit() for ch in cleaned)
        weird_chars = sum(1 for ch in cleaned if not ch.isalnum() and ch not in "-_'’/")
        suspect = bool(
            (has_alpha and has_digit and len(cleaned) >= 3)
            or weird_chars >= 2
            or (len(cleaned) == 1 and cleaned not in "aAI0123456789")
        )
        results.append({
            "text": tok,
            "confidence": 0.45 if suspect else 0.92,
            "suspect": suspect,
        })
    return results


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


def _pdf_input_is_encrypted(pdf_bytes: bytes) -> bool:
    """Report whether the raw PDF carries an /Encrypt dictionary."""
    try:
        return bool(PdfReader(io.BytesIO(pdf_bytes)).is_encrypted)
    except Exception:
        return False


def _open_pymupdf_doc(pdf_bytes: bytes, password: str = "") -> Any:
    if not PYMUPDF_AVAILABLE:
        raise RuntimeError("PyMuPDF (fitz) is required for raster page rendering and text search.")
    doc = pymupdf.open(stream=pdf_bytes, filetype="pdf")
    if doc.needs_pass and not doc.authenticate(password or ""):
        doc.close()
        raise ValueError("PDF is password-protected or password is invalid.")
    return doc


def _extract_pdf_version(pdf_bytes: bytes) -> str:
    """Read the PDF header version (e.g. '1.7') from the raw bytes."""
    m = re.search(rb"%PDF-(\d+\.\d+)", pdf_bytes[:1024])
    return m.group(1).decode("ascii") if m else ""


def _empty_inspect_properties(pdf_version: str = "", needs_password: bool = False) -> dict[str, Any]:
    return {
        "pdf_version": pdf_version,
        "creator": "",
        "producer": "",
        "keywords": "",
        "tagged": False,
        "fonts": [],
        "font_count": 0,
        "embedded_font_count": 0,
        "form_field_count": 0,
        "layers": [],
        "attachments": [],
        "permissions": {
            "print": False,
            "modify": False,
            "copy": False,
            "annotate": False,
            "fill_forms": False,
            "accessibility": False,
            "assemble": False,
            "print_hq": False,
            "needs_password": needs_password,
        },
    }


def _pymupdf_permissions_map(perms: int, needs_password: bool) -> dict[str, bool]:
    return {
        "print": bool(perms & pymupdf.PDF_PERM_PRINT),
        "modify": bool(perms & pymupdf.PDF_PERM_MODIFY),
        "copy": bool(perms & pymupdf.PDF_PERM_COPY),
        "annotate": bool(perms & pymupdf.PDF_PERM_ANNOTATE),
        "fill_forms": bool(perms & pymupdf.PDF_PERM_FORM),
        "accessibility": bool(perms & pymupdf.PDF_PERM_ACCESSIBILITY),
        "assemble": bool(perms & pymupdf.PDF_PERM_ASSEMBLE),
        "print_hq": bool(perms & pymupdf.PDF_PERM_PRINT_HQ),
        "needs_password": bool(needs_password),
    }


