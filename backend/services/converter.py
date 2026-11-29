"""Comprehensive local file conversion service supporting Documents, Images, and Text.
Inspired by Filee (filee.sh / KnifeLemon/Filee) — 100% local, offline, and private.
"""

import csv
import io
import json
import os
import shutil
import subprocess
import tempfile
import zipfile
from functools import lru_cache
from pathlib import Path
from typing import Any, Optional

from fastapi import HTTPException
from fastapi.responses import FileResponse
from PIL import Image

try:
    import xlsxwriter

    XLSX_AVAILABLE = True
except ImportError:
    XLSX_AVAILABLE = False

from backend.config import CONVERT_DIR, UPLOAD_DIR, safe_filename, safe_resolve

try:
    from PyPDF2 import PdfReader
    from docx import Document
    from docx.enum.text import WD_PARAGRAPH_ALIGNMENT
    from docx.shared import Pt

    DOCX_AVAILABLE = True
except ImportError:
    DOCX_AVAILABLE = False

try:
    from reportlab.lib.pagesizes import letter
    from reportlab.lib.styles import ParagraphStyle, getSampleStyleSheet
    from reportlab.platypus import Paragraph, SimpleDocTemplate, Spacer

    REPORTLAB_AVAILABLE = True
except ImportError:
    REPORTLAB_AVAILABLE = False

try:
    import markdown as md_parser

    MARKDOWN_AVAILABLE = True
except ImportError:
    MARKDOWN_AVAILABLE = False


try:
    from pptx import Presentation
    from pptx.util import Inches as PptxInches, Pt as PptxPt

    PPTX_AVAILABLE = True
except ImportError:
    PPTX_AVAILABLE = False


# Supported formats mapping (source extension -> list of target extensions)
SUPPORTED_FORMATS: dict[str, list[str]] = {
    # Documents
    "pdf": ["docx", "pptx", "txt"],
    "docx": ["pdf", "pptx", "txt", "md"],
    "pptx": ["pdf", "docx", "txt", "md"],
    "ppt": ["pdf", "docx", "txt", "md"],
    "txt": ["pdf", "pptx", "docx", "md"],
    "md": ["pdf", "pptx", "docx", "html", "txt"],
    # Images
    "png": ["webp", "jpg", "pdf", "bmp", "ico"],
    "jpg": ["webp", "png", "pdf", "bmp", "ico"],
    "jpeg": ["webp", "png", "pdf", "bmp", "ico"],
    "webp": ["png", "jpg", "pdf", "bmp", "ico"],
    "bmp": ["png", "webp", "jpg", "pdf", "ico"],
    "tiff": ["png", "webp", "jpg", "pdf"],
    "gif": ["png", "webp", "jpg", "pdf", "mp4"],
    "ico": ["png", "webp", "jpg"],
    # Data & Spreadsheets
    "csv": ["xlsx", "json", "html"],
    "json": ["csv", "txt"],
    # Video & Media (Audio extraction & transcode)
    "mp4": ["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "gif", "webm"],
    "mkv": ["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "gif", "mp4", "webm"],
    "mov": ["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "gif", "mp4"],
    "avi": ["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "mp4"],
    "webm": ["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "mp4", "gif"],
    # Audio cross-conversion
    "mp3": ["wav", "aac", "flac", "ogg", "m4a", "mp4a"],
    "wav": ["mp3", "aac", "flac", "ogg", "m4a", "mp4a"],
    "aac": ["mp3", "wav", "flac", "ogg", "m4a", "mp4a"],
    "flac": ["mp3", "wav", "aac", "ogg", "m4a", "mp4a"],
    "ogg": ["mp3", "wav", "aac", "flac", "m4a", "mp4a"],
    "m4a": ["mp3", "wav", "aac", "flac", "ogg", "mp4a"],
    "mp4a": ["mp3", "wav", "aac", "flac", "ogg", "m4a"],
}

DEFAULT_TARGETS: dict[str, str] = {
    "pdf": "docx",
    "docx": "pdf",
    "pptx": "pdf",
    "ppt": "pdf",
    "txt": "pdf",
    "md": "pdf",
    "png": "jpg",
    "jpg": "png",
    "jpeg": "png",
    "webp": "png",
    "bmp": "png",
    "tiff": "png",
    "gif": "png",
    "ico": "png",
    "csv": "xlsx",
    "json": "csv",
    "mp4": "mp3",
    "mkv": "mp3",
    "mov": "mp4",
    "avi": "mp4",
    "webm": "mp4",
    "mp3": "wav",
    "wav": "mp3",
    "aac": "mp3",
    "flac": "mp3",
    "ogg": "mp3",
    "m4a": "mp3",
    "mp4a": "mp3",
}


@lru_cache(maxsize=1)
def has_ffmpeg() -> bool:
    """Return whether ffmpeg CLI is installed and available."""
    try:
        subprocess.run(["ffmpeg", "-version"], capture_output=True, timeout=3, check=False)
        return True
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        return False


@lru_cache(maxsize=1)
def has_libreoffice() -> bool:
    """Return whether LibreOffice CLI is installed."""
    try:
        subprocess.run(["libreoffice", "--version"], capture_output=True, timeout=5, check=False)
        return True
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        return False


@lru_cache(maxsize=1)
def has_ms_word() -> bool:
    """Return whether Windows MS Word COM automation libraries are available."""
    try:
        import comtypes.client  # noqa: F401
        import pythoncom  # noqa: F401

        return True
    except ImportError:
        return False


def get_converter_capabilities() -> dict[str, bool]:
    """Report available document conversion backends."""
    return {
        "pdf_to_docx": DOCX_AVAILABLE,
        "docx_to_pdf": REPORTLAB_AVAILABLE or has_libreoffice() or has_ms_word(),
        "images": True,
        "text_to_pdf": True,
        "libreoffice": has_libreoffice(),
        "ms_word": has_ms_word(),
        "ffmpeg": has_ffmpeg(),
        "spreadsheets": XLSX_AVAILABLE,
    }


def get_supported_target_formats(source_ext: str) -> list[str]:
    """Return a list of valid target formats for the given source extension."""
    norm = source_ext.lower().lstrip(".")
    return SUPPORTED_FORMATS.get(norm, [])


def get_default_target_format(source_ext: str) -> Optional[str]:
    """Return the primary recommended target format for an extension."""
    norm = source_ext.lower().lstrip(".")
    return DEFAULT_TARGETS.get(norm)


# ---- Conversion Handlers ----


def convert_pdf_to_docx(pdf_bytes: bytes, out_path: str) -> None:
    if not DOCX_AVAILABLE:
        raise RuntimeError("PyPDF2 and python-docx are required for PDF to DOCX conversion.")
    doc = Document()
    with io.BytesIO(pdf_bytes) as fh:
        reader = PdfReader(fh)
        for index, page in enumerate(reader.pages):
            text = (page.extract_text() or "").strip()
            if index > 0:
                doc.add_page_break()
            if text:
                for block in text.split("\n\n"):
                    cleaned = block.strip()
                    if cleaned:
                        doc.add_paragraph(cleaned)
    doc.save(out_path)


def convert_pdf_to_txt(pdf_bytes: bytes, out_path: str) -> None:
    lines: list[str] = []
    with io.BytesIO(pdf_bytes) as fh:
        reader = PdfReader(fh)
        for index, page in enumerate(reader.pages):
            lines.append(f"--- Page {index + 1} ---")
            lines.append(page.extract_text() or "")
            lines.append("")
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


def convert_docx_to_pdf(docx_bytes: bytes, out_path: str) -> None:
    """Convert DOCX to PDF using LibreOffice/Word if available, or native ReportLab."""
    tmp_docx = ""
    try:
        with tempfile.NamedTemporaryFile(delete=False, suffix=".docx") as tmp:
            tmp.write(docx_bytes)
            tmp_docx = tmp.name

        # 1. Try LibreOffice if present
        if has_libreoffice():
            try:
                res = subprocess.run(
                    [
                        "libreoffice",
                        "--headless",
                        "--convert-to",
                        "pdf",
                        "--outdir",
                        os.path.dirname(os.path.abspath(out_path)),
                        tmp_docx,
                    ],
                    capture_output=True,
                    timeout=30,
                    check=False,
                )
                generated_pdf = os.path.splitext(tmp_docx)[0] + ".pdf"
                if res.returncode == 0 and os.path.exists(generated_pdf):
                    shutil.move(generated_pdf, out_path)
                    return
            except Exception:
                pass

        # 2. Try Word COM if on Windows and configured
        if has_ms_word():
            try:
                import comtypes.client
                import pythoncom

                pythoncom.CoInitialize()
                word = comtypes.client.CreateObject("Word.Application")
                try:
                    doc = word.Documents.Open(os.path.abspath(tmp_docx))
                    doc.SaveAs(os.path.abspath(out_path), FileFormat=17)
                    doc.Close()
                    if os.path.exists(out_path):
                        return
                finally:
                    word.Quit()
                    pythoncom.CoUninitialize()
            except Exception:
                pass

        # 3. Native ReportLab fallback (100% local, no external suite needed)
        if REPORTLAB_AVAILABLE and DOCX_AVAILABLE:
            doc_read = Document(io.BytesIO(docx_bytes))
            pdf_doc = SimpleDocTemplate(out_path, pagesize=letter)
            styles = getSampleStyleSheet()
            story = []

            for p in doc_read.paragraphs:
                txt = p.text.strip()
                if txt:
                    # Clean text for XML entities in ReportLab Paragraph
                    safe_txt = txt.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
                    style = styles["Normal"]
                    if p.style.name.startswith("Heading 1"):
                        style = styles["Heading1"]
                    elif p.style.name.startswith("Heading 2"):
                        style = styles["Heading2"]
                    elif p.style.name.startswith("Heading 3"):
                        style = styles["Heading3"]
                    story.append(Paragraph(safe_txt, style))
                    story.append(Spacer(1, 8))

            if not story:
                story.append(Paragraph("Empty Document", styles["Normal"]))

            pdf_doc.build(story)
            return

        raise RuntimeError("No suitable DOCX to PDF conversion engine found.")
    finally:
        if tmp_docx and os.path.exists(tmp_docx):
            try:
                os.unlink(tmp_docx)
            except OSError:
                pass


def convert_docx_to_txt(docx_bytes: bytes, out_path: str) -> None:
    if not DOCX_AVAILABLE:
        raise RuntimeError("python-docx is required.")
    doc = Document(io.BytesIO(docx_bytes))
    text = "\n\n".join(p.text for p in doc.paragraphs if p.text.strip())
    with open(out_path, "w", encoding="utf-8") as f:
        f.write(text)


def convert_docx_to_md(docx_bytes: bytes, out_path: str) -> None:
    if not DOCX_AVAILABLE:
        raise RuntimeError("python-docx is required.")
    doc = Document(io.BytesIO(docx_bytes))
    lines: list[str] = []
    for p in doc.paragraphs:
        txt = p.text.strip()
        if not txt:
            continue
        if p.style.name.startswith("Heading 1"):
            lines.append(f"# {txt}")
        elif p.style.name.startswith("Heading 2"):
            lines.append(f"## {txt}")
        elif p.style.name.startswith("Heading 3"):
            lines.append(f"### {txt}")
        else:
            lines.append(txt)
        lines.append("")
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


def convert_image(
    image_bytes: bytes,
    out_path: str,
    target_fmt: str,
    quality: int = 85,
    scale: int = 100,
) -> None:
    """Convert an image to another format using Pillow with optional quality and resize."""
    img = Image.open(io.BytesIO(image_bytes))

    # Apply scaling if requested
    if scale and scale < 100:
        new_w = max(1, int(img.width * scale / 100))
        new_h = max(1, int(img.height * scale / 100))
        img = img.resize((new_w, new_h), Image.Resampling.LANCZOS)

    # Normalize format for PIL
    fmt_upper = target_fmt.upper()
    if fmt_upper in ("JPG", "JPEG"):
        fmt_upper = "JPEG"
        if img.mode in ("RGBA", "LA", "P"):
            bg = Image.new("RGB", img.size, (255, 255, 255))
            if img.mode == "RGBA":
                bg.paste(img, mask=img.split()[3])
            else:
                bg.paste(img.convert("RGBA"))
            img = bg
        elif img.mode != "RGB":
            img = img.convert("RGB")
        img.save(out_path, format="JPEG", quality=max(10, min(100, quality)))
        return

    if fmt_upper == "WEBP":
        img.save(out_path, format="WEBP", quality=max(10, min(100, quality)))
        return

    if fmt_upper == "ICO":
        if img.mode != "RGBA":
            img = img.convert("RGBA")
        img.save(out_path, format="ICO", sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
        return

    if fmt_upper == "PDF":
        if img.mode in ("RGBA", "LA", "P"):
            bg = Image.new("RGB", img.size, (255, 255, 255))
            if img.mode == "RGBA":
                bg.paste(img, mask=img.split()[3])
            else:
                bg.paste(img.convert("RGBA"))
            img = bg
        elif img.mode != "RGB":
            img = img.convert("RGB")
        img.save(out_path, format="PDF")
        return

    img.save(out_path, format=fmt_upper)


def convert_media(
    content: bytes,
    src_ext: str,
    target: str,
    bitrate: str = "192k",
    out_path: str = "",
) -> None:
    """Convert audio/video using ffmpeg with 0-dependency native execution."""
    with tempfile.NamedTemporaryFile(delete=False, suffix=f".{src_ext}") as tmp_in:
        tmp_in.write(content)
        tmp_in_path = tmp_in.name

    try:
        cmd = ["ffmpeg", "-y", "-i", tmp_in_path]
        if target == "gif":
            # High-quality 10fps animated GIF capped at 480px width for social/web
            cmd += ["-t", "15", "-vf", "fps=10,scale=480:-1:flags=lanczos", out_path]
        elif target in ("mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a"):
            cmd += ["-vn"]
            if target == "mp3":
                cmd += ["-b:a", bitrate, "-c:a", "libmp3lame"]
            elif target == "mp4a":
                cmd += ["-b:a", bitrate, "-c:a", "aac", "-f", "mp4"]
            elif target in ("aac", "m4a"):
                cmd += ["-b:a", bitrate, "-c:a", "aac"]
            elif target == "ogg":
                cmd += ["-b:a", bitrate, "-c:a", "libvorbis"]
            cmd += [out_path]
        elif target in ("mp4", "webm"):
            vcodec = "libx264" if target == "mp4" else "libvpx-vp9"
            cmd += ["-c:v", vcodec, "-preset", "fast", "-crf", "23", "-c:a", "aac", out_path]
        else:
            cmd += [out_path]

        res = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        if res.returncode != 0 or not os.path.exists(out_path) or os.path.getsize(out_path) == 0:
            err = res.stderr.decode("utf-8", errors="replace")[-400:]
            raise RuntimeError(f"FFmpeg conversion failed: {err}")
    finally:
        if os.path.exists(tmp_in_path):
            try:
                os.unlink(tmp_in_path)
            except OSError:
                pass


def convert_csv_to_xlsx(content: bytes, out_path: str) -> None:
    """Convert CSV data to a formatted Excel XLSX workbook."""
    text = content.decode("utf-8", errors="replace")
    wb = xlsxwriter.Workbook(out_path)
    ws = wb.add_worksheet("Data")
    reader = csv.reader(io.StringIO(text))
    for r_idx, row in enumerate(reader):
        for c_idx, val in enumerate(row):
            try:
                if "." in val:
                    ws.write_number(r_idx, c_idx, float(val))
                else:
                    ws.write_number(r_idx, c_idx, int(val))
            except ValueError:
                ws.write(r_idx, c_idx, val)
    wb.close()


def convert_csv_to_json(content: bytes, out_path: str) -> None:
    """Convert CSV data to JSON array of objects."""
    text = content.decode("utf-8", errors="replace")
    reader = csv.DictReader(io.StringIO(text))
    rows = list(reader)
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(rows, f, indent=2)


def convert_csv_to_html(content: bytes, out_path: str) -> None:
    """Convert CSV data to an HTML table."""
    text = content.decode("utf-8", errors="replace")
    reader = csv.reader(io.StringIO(text))
    html_lines = [
        "<!DOCTYPE html><html><head><meta charset='utf-8'><style>",
        "table { border-collapse: collapse; width: 100%; font-family: sans-serif; }",
        "th, td { border: 1px solid #ddd; padding: 8px; text-align: left; }",
        "th { background-color: #f2f2f2; } tr:nth-child(even){ background-color: #f9f9f9; }",
        "</style></head><body><table>",
    ]
    is_header = True
    for row in reader:
        tag = "th" if is_header else "td"
        cells = "".join(f"<{tag}>{c}</{tag}>" for c in row)
        html_lines.append(f"<tr>{cells}</tr>")
        is_header = False
    html_lines.append("</table></body></html>")
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("\n".join(html_lines))


def convert_json_to_csv(content: bytes, out_path: str) -> None:
    """Convert JSON array of objects to CSV."""
    data = json.loads(content.decode("utf-8", errors="replace"))
    if not isinstance(data, list) or not data or not isinstance(data[0], dict):
        raise RuntimeError("JSON for CSV conversion must be a non-empty array of objects.")
    keys = list(data[0].keys())
    with open(out_path, "w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=keys)
        writer.writeheader()
        writer.writerows(data)


def _write_plain_pdf(text: str, out_path: str) -> None:
    """Write a minimal valid multi-page PDF 1.4 file from plain text without external deps."""
    import textwrap

    wrapped_lines: list[str] = []
    for raw_line in text.splitlines() or [""]:
        if not raw_line.strip():
            wrapped_lines.append("")
        else:
            wrapped_lines.extend(textwrap.wrap(raw_line, width=88) or [""])
    if not wrapped_lines:
        wrapped_lines = ["Empty Document"]

    lines_per_page = 48
    pages = [
        wrapped_lines[i : i + lines_per_page]
        for i in range(0, len(wrapped_lines), lines_per_page)
    ]

    # Object 1: Catalog, Object 2: Pages, Object 3: Font (Helvetica), then (Page, Content) pairs
    objects: list[bytes] = [b"", b"", b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    page_ids: list[int] = []

    for page_lines in pages:
        content_ops = ["BT", "/F1 11 Tf", "54 740 Td", "14 TL"]
        for line in page_lines:
            safe = (
                line.encode("latin-1", errors="replace")
                .decode("latin-1")
                .replace("\\", "\\\\")
                .replace("(", "\\(")
                .replace(")", "\\)")
            )
            content_ops.append(f"({safe}) Tj T*")
        content_ops.append("ET")
        stream_bytes = "\n".join(content_ops).encode("latin-1")

        page_obj_num = len(objects) + 1
        content_obj_num = page_obj_num + 1
        page_ids.append(page_obj_num)

        page_dict = (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
            f"/Resources << /Font << /F1 3 0 R >> >> /Contents {content_obj_num} 0 R >>"
        ).encode("ascii")
        content_obj = (
            f"<< /Length {len(stream_bytes)} >>\nstream\n".encode("ascii")
            + stream_bytes
            + b"\nendstream"
        )
        objects.append(page_dict)
        objects.append(content_obj)

    kids_str = " ".join(f"{pid} 0 R" for pid in page_ids)
    objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>"
    objects[1] = f"<< /Type /Pages /Kids [{kids_str}] /Count {len(page_ids)} >>".encode("ascii")

    pdf_chunks = [b"%PDF-1.4\n"]
    offsets = [0]
    for idx, body in enumerate(objects, start=1):
        offsets.append(sum(len(c) for c in pdf_chunks))
        pdf_chunks.append(f"{idx} 0 obj\n".encode("ascii") + body + b"\nendobj\n")

    xref_offset = sum(len(c) for c in pdf_chunks)
    xref_lines = [f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode("ascii")]
    for off in offsets[1:]:
        xref_lines.append(f"{off:010d} 00000 n \n".encode("ascii"))

    trailer = (
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\n"
        f"startxref\n{xref_offset}\n%%EOF\n"
    ).encode("ascii")

    Path(out_path).write_bytes(b"".join(pdf_chunks + xref_lines + [trailer]))


def convert_text_to_pdf(text_bytes: bytes, out_path: str) -> None:
    text = text_bytes.decode("utf-8", errors="replace")
    if not REPORTLAB_AVAILABLE:
        _write_plain_pdf(text, out_path)
        return
    pdf_doc = SimpleDocTemplate(out_path, pagesize=letter)
    styles = getSampleStyleSheet()
    story = []

    for block in text.split("\n\n"):
        block = block.strip()
        if block:
            safe_txt = block.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("\n", "<br/>")
            story.append(Paragraph(safe_txt, styles["Normal"]))
            story.append(Spacer(1, 8))

    if not story:
        story.append(Paragraph("Empty Document", styles["Normal"]))

    pdf_doc.build(story)


def convert_text_to_docx(text_bytes: bytes, out_path: str) -> None:
    if not DOCX_AVAILABLE:
        raise RuntimeError("python-docx is required.")
    text = text_bytes.decode("utf-8", errors="replace")
    doc = Document()
    for block in text.split("\n\n"):
        cleaned = block.strip()
        if cleaned:
            doc.add_paragraph(cleaned)
    doc.save(out_path)


def convert_md_to_html(md_bytes: bytes, out_path: str) -> None:
    text = md_bytes.decode("utf-8", errors="replace")
    if MARKDOWN_AVAILABLE:
        body = md_parser.markdown(text, extensions=["tables", "fenced_code"])
    else:
        body = f"<pre>{text}</pre>"
    html_content = (
        "<!DOCTYPE html><html><head><meta charset='utf-8'>"
        "<style>body{font-family:sans-serif;max-width:800px;margin:2rem auto;line-height:1.6;padding:0 1rem;}</style>"
        f"</head><body>{body}</body></html>"
    )
    with open(out_path, "w", encoding="utf-8") as f:
        f.write(html_content)


def extract_pptx_slides(pptx_bytes: bytes) -> list[dict[str, Any]]:
    """Extract slide titles and bullet content from PPTX."""
    if not PPTX_AVAILABLE:
        raise RuntimeError("python-pptx is not installed on this system.")
    prs = Presentation(io.BytesIO(pptx_bytes))
    slides_data = []
    for i, slide in enumerate(prs.slides, start=1):
        title = ""
        paragraphs = []
        for shape in slide.shapes:
            if shape.has_text_frame:
                text = shape.text_frame.text.strip()
                if not text:
                    continue
                if shape == slide.shapes.title or (not title and len(text) < 100 and "\n" not in text):
                    title = text
                else:
                    for p in shape.text_frame.paragraphs:
                        p_text = p.text.strip()
                        if p_text and p_text != title:
                            paragraphs.append(p_text)
        if not title:
            title = f"Slide {i}"
        slides_data.append({"index": i, "title": title, "body": paragraphs})
    return slides_data


def convert_pptx_to_docx(pptx_bytes: bytes, out_path: str) -> None:
    if not DOCX_AVAILABLE:
        raise RuntimeError("python-docx is not installed.")
    slides = extract_pptx_slides(pptx_bytes)
    doc = Document()
    doc.add_heading("Presentation Outline", level=0)
    for slide in slides:
        doc.add_heading(f"{slide['index']}. {slide['title']}", level=1)
        for line in slide["body"]:
            doc.add_paragraph(line, style="List Bullet")
        doc.add_paragraph()
    doc.save(out_path)


def convert_pptx_to_txt(pptx_bytes: bytes, out_path: str) -> None:
    slides = extract_pptx_slides(pptx_bytes)
    lines = []
    for slide in slides:
        lines.append(f"=== Slide {slide['index']}: {slide['title']} ===")
        for line in slide["body"]:
            lines.append(f"• {line}")
        lines.append("")
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


def convert_pptx_to_md(pptx_bytes: bytes, out_path: str) -> None:
    slides = extract_pptx_slides(pptx_bytes)
    lines = ["# Presentation Slides\n"]
    for slide in slides:
        lines.append(f"## Slide {slide['index']}: {slide['title']}\n")
        for line in slide["body"]:
            lines.append(f"- {line}")
        lines.append("")
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


def convert_pptx_to_pdf(pptx_bytes: bytes, out_path: str) -> None:
    if not REPORTLAB_AVAILABLE:
        raise RuntimeError("reportlab is not installed.")
    from reportlab.lib.pagesizes import landscape, letter
    from reportlab.platypus import PageBreak

    slides = extract_pptx_slides(pptx_bytes)
    styles = getSampleStyleSheet()
    title_style = ParagraphStyle(
        "SlideTitle",
        parent=styles["Heading1"],
        fontSize=20,
        leading=24,
        textColor="#1e293b",
        spaceAfter=12,
    )
    bullet_style = ParagraphStyle(
        "SlideBullet",
        parent=styles["Normal"],
        fontSize=12,
        leading=16,
        textColor="#334155",
        spaceAfter=6,
        leftIndent=16,
    )

    doc = SimpleDocTemplate(
        out_path,
        pagesize=landscape(letter),
        leftMargin=36,
        rightMargin=36,
        topMargin=32,
        bottomMargin=32,
    )
    story = []
    for i, slide in enumerate(slides):
        story.append(Paragraph(f"<b>{slide['title']}</b>", title_style))
        story.append(Spacer(1, 8))
        for line in slide["body"]:
            escaped = line.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
            story.append(Paragraph(f"&bull; {escaped}", bullet_style))
        if i < len(slides) - 1:
            story.append(PageBreak())

    if not story:
        story.append(Paragraph("Empty Presentation", title_style))
    doc.build(story)


def convert_text_to_pptx(slides_data: list[tuple[str, list[str]]], out_path: str) -> None:
    if not PPTX_AVAILABLE:
        raise RuntimeError("python-pptx is not installed.")
    prs = Presentation()
    for title, bullets in slides_data:
        slide = prs.slides.add_slide(prs.slide_layouts[1])
        slide.shapes.title.text = title
        tf = slide.placeholders[1].text_frame
        for i, b in enumerate(bullets):
            if i == 0:
                tf.text = b
            else:
                p = tf.add_paragraph()
                p.text = b
    if not prs.slides:
        slide = prs.slides.add_slide(prs.slide_layouts[0])
        slide.shapes.title.text = "FastMojo Document"
    prs.save(out_path)


def convert_any_to_pptx(content: bytes, src_ext: str, out_path: str) -> None:
    slides_content: list[tuple[str, list[str]]] = []
    if src_ext in ("txt", "md"):
        raw_text = content.decode("utf-8", errors="replace")
        blocks = raw_text.split("\n# ") if "\n# " in raw_text else raw_text.split("\n\n\n")
        for i, block in enumerate(blocks, start=1):
            lines = [l.strip() for l in block.split("\n") if l.strip()]
            if not lines:
                continue
            title = lines[0].lstrip("#").strip()
            bullets = [l.lstrip("-*•").strip() for l in lines[1:] if l]
            slides_content.append((title or f"Slide {i}", bullets or ["(Content section)"]))
    elif src_ext == "docx" and DOCX_AVAILABLE:
        doc = Document(io.BytesIO(content))
        current_title = "Document Overview"
        current_bullets = []
        for p in doc.paragraphs:
            text = p.text.strip()
            if not text:
                continue
            if p.style.name.startswith("Heading"):
                if current_bullets or current_title != "Document Overview":
                    slides_content.append((current_title, current_bullets or [""]))
                current_title = text
                current_bullets = []
            else:
                current_bullets.append(text)
        if current_title or current_bullets:
            slides_content.append((current_title, current_bullets))
    elif src_ext == "pdf":
        reader = PdfReader(io.BytesIO(content))
        for i, page in enumerate(reader.pages, start=1):
            text = page.extract_text() or ""
            lines = [l.strip() for l in text.split("\n") if l.strip()]
            title = lines[0] if lines else f"Page {i}"
            bullets = lines[1:8] if len(lines) > 1 else ["(Slide content)"]
            slides_content.append((title, bullets))
    else:
        slides_content.append(("Imported Document", ["Direct conversion via FastMojo Filee engine."]))

    convert_text_to_pptx(slides_content, out_path)


# ---- Main Dispatcher ----


def convert_uploaded_document(
    original_filename: str,
    content: bytes,
    target_format: Optional[str] = None,
    quality: Optional[int] = None,
    scale: Optional[int] = None,
    bitrate: Optional[str] = None,
) -> dict[str, Any]:
    """Convert uploaded bytes to target format and persist result into ``CONVERT_DIR``."""
    clean_name = safe_filename(original_filename)
    stem = Path(clean_name).stem
    src_ext = Path(clean_name).suffix.lower().lstrip(".")

    if not src_ext:
        return {"success": False, "error": "Uploaded file has no extension."}

    valid_targets = get_supported_target_formats(src_ext)
    if not valid_targets:
        return {
            "success": False,
            "error": f"Unsupported input format '.{src_ext}'. Supported: {', '.join(SUPPORTED_FORMATS.keys())}",
        }

    # If target_format is not given, pick default
    target = (target_format or get_default_target_format(src_ext) or "").lower().lstrip(".")
    if target not in valid_targets:
        return {
            "success": False,
            "error": f"Cannot convert '.{src_ext}' to '.{target}'. Available targets: {', '.join(valid_targets)}",
        }

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    out_filename = f"{stem}.{target}"
    dest_path = safe_resolve(CONVERT_DIR, out_filename)

    with tempfile.NamedTemporaryFile(delete=False, suffix=f".{target}") as tmp_out:
        tmp_out_path = tmp_out.name

    try:
        # 1. Media / Audio / Video (FFmpeg)
        if src_ext in (
            "mp4", "mkv", "mov", "avi", "webm",
            "mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "wma",
        ):
            convert_media(content, src_ext, target, bitrate=bitrate or "192k", out_path=tmp_out_path)

        # 2. Spreadsheets & Data
        elif src_ext == "csv":
            if target == "xlsx":
                convert_csv_to_xlsx(content, tmp_out_path)
            elif target == "json":
                convert_csv_to_json(content, tmp_out_path)
            elif target == "html":
                convert_csv_to_html(content, tmp_out_path)
        elif src_ext == "json":
            if target == "csv":
                convert_json_to_csv(content, tmp_out_path)
            elif target == "txt":
                with open(tmp_out_path, "wb") as f:
                    f.write(content)

        # 3. Presentations & Documents
        elif src_ext in ("pptx", "ppt"):
            if target == "pdf":
                convert_pptx_to_pdf(content, tmp_out_path)
            elif target == "docx":
                convert_pptx_to_docx(content, tmp_out_path)
            elif target == "txt":
                convert_pptx_to_txt(content, tmp_out_path)
            elif target == "md":
                convert_pptx_to_md(content, tmp_out_path)
            elif target == "pptx":
                with open(tmp_out_path, "wb") as f:
                    f.write(content)

        elif target == "pptx":
            convert_any_to_pptx(content, src_ext, tmp_out_path)

        elif src_ext == "pdf":
            if target == "docx":
                convert_pdf_to_docx(content, tmp_out_path)
            elif target == "txt":
                convert_pdf_to_txt(content, tmp_out_path)

        elif src_ext == "docx":
            if target == "pdf":
                convert_docx_to_pdf(content, tmp_out_path)
            elif target == "txt":
                convert_docx_to_txt(content, tmp_out_path)
            elif target == "md":
                convert_docx_to_md(content, tmp_out_path)

        elif src_ext in ("png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif", "ico"):
            convert_image(
                content,
                tmp_out_path,
                target,
                quality=quality or 85,
                scale=scale or 100,
            )

        elif src_ext in ("txt", "md"):
            if target == "pdf":
                convert_text_to_pdf(content, tmp_out_path)
            elif target == "docx":
                convert_text_to_docx(content, tmp_out_path)
            elif target == "html":
                convert_md_to_html(content, tmp_out_path)
            elif target in ("txt", "md"):
                with open(tmp_out_path, "wb") as f:
                    f.write(content)
        else:
            raise RuntimeError(f"Unhandled conversion pair: {src_ext} -> {target}")

        shutil.copy2(tmp_out_path, dest_path)
        direction = f"{src_ext.upper()} → {target.upper()}"

        return {
            "success": True,
            "filename": out_filename,
            "direction": direction,
            "size": dest_path.stat().st_size,
        }
    except Exception as exc:
        return {"success": False, "error": str(exc)}
    finally:
        if os.path.exists(tmp_out_path):
            try:
                os.unlink(tmp_out_path)
            except OSError:
                pass


def create_batch_zip(filenames: Optional[list[str]] = None) -> Path:
    """Create a zip archive of converted files in CONVERT_DIR for batch download."""
    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    zip_path = CONVERT_DIR / "FastMojo_Batch_Converted.zip"
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED) as zf:
        if filenames:
            for fn in filenames:
                clean = safe_filename(fn)
                fp = safe_resolve(CONVERT_DIR, clean)
                if fp.exists() and fp.is_file():
                    zf.write(fp, arcname=clean)
        else:
            for fp in CONVERT_DIR.iterdir():
                if fp.is_file() and not fp.name.endswith(".zip") and not fp.name.startswith("."):
                    zf.write(fp, arcname=fp.name)
    return zip_path


def list_converted_files() -> list[dict[str, Any]]:
    """List converted documents stored in ``CONVERT_DIR`` sorted newest first."""
    if not CONVERT_DIR.exists():
        return []
    files = [
        p
        for p in CONVERT_DIR.iterdir()
        if p.is_file() and not p.name.startswith(".")
    ]
    files.sort(key=lambda p: p.stat().st_mtime, reverse=True)
    return [
        {
            "filename": p.name,
            "size": p.stat().st_size,
            "modified": p.stat().st_mtime,
        }
        for p in files
    ]


def get_converted_file_response(filename: str) -> FileResponse:
    """Return a download response for a converted document."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(CONVERT_DIR, clean_name)
    if not file_path.exists():
        legacy_path = safe_resolve(UPLOAD_DIR, clean_name)
        if legacy_path.exists() and legacy_path.is_file():
            file_path = legacy_path
        else:
            raise HTTPException(status_code=404, detail="Converted file not found")
    return FileResponse(file_path, filename=clean_name, media_type="application/octet-stream")


def delete_converted_file(filename: str) -> str:
    """Delete a converted file from ``CONVERT_DIR``."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(CONVERT_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="Converted file not found")
    file_path.unlink()
    return clean_name
