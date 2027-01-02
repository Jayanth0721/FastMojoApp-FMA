"""Comprehensive local file conversion service supporting Documents, Images, and Text.
Inspired by Filee (filee.sh / KnifeLemon/Filee) — 100% local, offline, and private.
"""

import csv
import io
import json
import os
import re
import shutil
import subprocess
import tempfile
import gzip
import bz2
import lzma
import tarfile
import tomllib
import xml.etree.ElementTree as ET
import zipfile
import yaml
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

from backend.config import CONVERT_DIR, UPLOAD_DIR, find_bundled_binary, hidden_subprocess_kwargs, safe_filename, safe_resolve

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
    "gif": ["png", "webp", "jpg", "pdf", "mp4", "apng"],
    "ico": ["png", "webp", "jpg"],
    # Data & Spreadsheets
    "csv": ["xlsx", "json", "jsonl", "yaml", "toml", "xml", "html"],
    "xlsx": ["csv", "json", "jsonl", "yaml", "toml", "xml", "html"],
    "json": ["jsonl", "yaml", "toml", "xml", "csv", "xlsx", "txt"],
    "jsonl": ["json", "yaml", "toml", "xml", "csv", "xlsx", "txt"],
    "ndjson": ["json", "yaml", "toml", "xml", "csv", "xlsx", "txt"],
    "yaml": ["json", "jsonl", "toml", "xml", "csv", "xlsx", "txt"],
    "yml": ["json", "jsonl", "toml", "xml", "csv", "xlsx", "txt"],
    "toml": ["json", "jsonl", "yaml", "xml", "csv", "xlsx", "txt"],
    "xml": ["json", "jsonl", "yaml", "toml", "csv", "xlsx", "txt"],
    # Video & Media (Audio extraction & transcode)
    "mp4": ["webm", "mov", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    "mkv": ["mp4", "webm", "mov", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    "mov": ["mp4", "webm", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    "avi": ["mp4", "webm", "mov", "mkv", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    "webm": ["mp4", "mov", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    "apng": ["gif", "mp4", "webm", "mov", "png", "webp"],
    # Audio cross-conversion
    "mp3": ["wav", "aac", "flac", "ogg", "m4a", "mp4a"],
    "wav": ["mp3", "aac", "flac", "ogg", "m4a", "mp4a"],
    "aac": ["mp3", "wav", "flac", "ogg", "m4a", "mp4a"],
    "flac": ["mp3", "wav", "aac", "ogg", "m4a", "mp4a"],
    "ogg": ["mp3", "wav", "aac", "flac", "m4a", "mp4a"],
    "m4a": ["mp3", "wav", "aac", "flac", "ogg", "mp4a"],
    "mp4a": ["mp3", "wav", "aac", "flac", "ogg", "m4a"],
    # Archives
    "zip": ["tar.gz", "tar.bz2", "tar.xz", "tar"],
    "tar": ["zip", "tar.gz", "tar.bz2", "tar.xz"],
    "tar.gz": ["zip", "tar", "tar.bz2", "tar.xz"],
    "tgz": ["zip", "tar", "tar.gz", "tar.bz2", "tar.xz"],
    "tar.bz2": ["zip", "tar", "tar.gz", "tar.xz"],
    "tbz2": ["zip", "tar", "tar.gz", "tar.bz2", "tar.xz"],
    "tar.xz": ["zip", "tar", "tar.gz", "tar.bz2"],
    "txz": ["zip", "tar", "tar.gz", "tar.bz2", "tar.xz"],
    "7z": ["zip", "tar.gz", "tar.bz2", "tar"],
    "rar": ["zip", "tar.gz", "tar.bz2", "tar"],
    # Subtitles
    "srt": ["vtt", "ass", "ssa", "smi", "lrc", "txt"],
    "vtt": ["srt", "ass", "ssa", "smi", "lrc", "txt"],
    "ass": ["srt", "vtt", "ssa", "smi", "lrc", "txt"],
    "ssa": ["srt", "vtt", "ass", "smi", "lrc", "txt"],
    "smi": ["srt", "vtt", "ass", "ssa", "lrc", "txt"],
    "sami": ["srt", "vtt", "ass", "ssa", "lrc", "txt"],
    "lrc": ["srt", "vtt", "ass", "ssa", "smi", "txt"],
    # E-Books & Rich Text
    "epub": ["pdf", "txt", "md", "html"],
    "rtf": ["pdf", "txt", "md", "html"],
}

SUBTITLE_EXTENSIONS = {"srt", "vtt", "ass", "ssa", "smi", "sami", "lrc"}
EBOOK_EXTENSIONS = {"epub", "rtf"}

ARCHIVE_EXTENSIONS = {"zip", "tar", "tar.gz", "tgz", "tar.bz2", "tbz2", "tar.xz", "txz", "7z", "rar"}
ARCHIVE_WRITE_TARGETS = ["zip", "tar.gz", "tar.bz2", "tar.xz", "tar"]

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
    "xlsx": "csv",
    "json": "yaml",
    "jsonl": "json",
    "ndjson": "json",
    "yaml": "json",
    "yml": "json",
    "toml": "json",
    "xml": "json",
    "apng": "gif",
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
    "zip": "tar.gz",
    "tar": "zip",
    "tar.gz": "zip",
    "tgz": "zip",
    "tar.bz2": "zip",
    "tbz2": "zip",
    "tar.xz": "zip",
    "txz": "zip",
    "7z": "zip",
    "rar": "zip",
    "srt": "vtt",
    "vtt": "srt",
    "ass": "srt",
    "ssa": "srt",
    "smi": "srt",
    "sami": "srt",
    "lrc": "srt",
    "epub": "pdf",
    "rtf": "pdf",
}


@lru_cache(maxsize=1)
def has_ffmpeg() -> bool:
    """Return whether ffmpeg CLI is bundled or installed on PATH (no cold subprocess)."""
    return find_bundled_binary("ffmpeg") is not None


@lru_cache(maxsize=1)
def has_libreoffice() -> bool:
    """Return whether LibreOffice CLI is installed on PATH (no cold subprocess)."""
    return find_bundled_binary("libreoffice") is not None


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
    targets = list(SUPPORTED_FORMATS.get(norm, []))
    if targets and norm not in ARCHIVE_EXTENSIONS:
        for arch in ("zip", "tar.gz"):
            if arch not in targets:
                targets.append(arch)
    return targets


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
                        find_bundled_binary("libreoffice") or "libreoffice",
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
                    **hidden_subprocess_kwargs(),
                )
                generated_pdf = os.path.splitext(tmp_docx)[0] + ".pdf"
                if res.returncode == 0 and os.path.exists(generated_pdf):
                    shutil.move(generated_pdf, out_path)
                    return
            except (OSError, subprocess.SubprocessError) as exc:
                print(f"[converter] LibreOffice DOCX->PDF fallback failed: {exc}")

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
            except Exception as exc:
                print(f"[converter] MS Word COM DOCX->PDF fallback failed: {exc}")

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
        ffmpeg_bin = find_bundled_binary("ffmpeg") or "ffmpeg"
        cmd = [ffmpeg_bin, "-y", "-i", tmp_in_path]
        if target == "gif":
            # High-quality 10fps animated GIF capped at 480px width for social/web
            cmd += ["-t", "15", "-vf", "fps=10,scale=480:-1:flags=lanczos", out_path]
        elif target == "apng":
            cmd += ["-t", "15", "-vf", "fps=10,scale=480:-1:flags=lanczos", "-f", "apng", "-plays", "0", out_path]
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
        elif target in ("mp4", "mov", "mkv", "avi"):
            cmd += ["-c:v", "libx264", "-preset", "fast", "-crf", "23", "-c:a", "aac", out_path]
        elif target == "webm":
            cmd += ["-c:v", "libvpx-vp9", "-crf", "30", "-b:v", "0", "-c:a", "libopus", out_path]
        else:
            cmd += [out_path]

        res = subprocess.run(cmd, capture_output=True, timeout=120, check=False, **hidden_subprocess_kwargs())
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
    if not XLSX_AVAILABLE:
        raise RuntimeError("xlsxwriter is not installed; XLSX export is unavailable.")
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


def _split_name_and_ext(clean_name: str) -> tuple[str, str]:
    """Split filename into (stem, ext), supporting compound archive extensions like .tar.gz."""
    lower = clean_name.lower()
    for comp in (".tar.gz", ".tar.bz2", ".tar.xz"):
        if lower.endswith(comp):
            return clean_name[: -len(comp)], comp.lstrip(".")
    p = Path(clean_name)
    return p.stem, p.suffix.lower().lstrip(".")


def _safe_extract_tar(tf: tarfile.TarFile, dest_dir: Path) -> None:
    """Safely extract tar members preventing path traversal."""
    root = dest_dir.resolve()
    for member in tf.getmembers():
        if member.issym() or member.islnk():
            continue
        target = (root / member.name).resolve()
        if not str(target).startswith(str(root)):
            raise RuntimeError(f"Unsafe archive entry path: {member.name}")
        tf.extract(member, root)


def _safe_extract_zip(zf: zipfile.ZipFile, dest_dir: Path) -> None:
    """Safely extract zip members preventing path traversal."""
    root = dest_dir.resolve()
    for info in zf.infolist():
        if info.is_dir():
            (root / info.filename).resolve().mkdir(parents=True, exist_ok=True)
            continue
        target = (root / info.filename).resolve()
        if not str(target).startswith(str(root)):
            raise RuntimeError(f"Unsafe archive entry path: {info.filename}")
        target.parent.mkdir(parents=True, exist_ok=True)
        with zf.open(info, "r") as src, open(target, "wb") as dst:
            shutil.copyfileobj(src, dst)


def convert_archive(
    content: bytes,
    src_ext: str,
    target_ext: str,
    out_path: str,
    original_filename: str = "",
) -> None:
    """Convert between archive formats (ZIP, TAR, TAR.GZ, TAR.BZ2, TAR.XZ, 7Z, RAR) or pack a file."""
    with tempfile.TemporaryDirectory() as tmp_work:
        work_dir = Path(tmp_work)
        stage_dir = work_dir / "extracted"
        stage_dir.mkdir(parents=True, exist_ok=True)

        if src_ext in ARCHIVE_EXTENSIONS:
            in_file = work_dir / f"input.{src_ext}"
            in_file.write_bytes(content)

            if src_ext == "zip":
                with zipfile.ZipFile(in_file, "r") as zf:
                    _safe_extract_zip(zf, stage_dir)
            elif src_ext in ("tar", "tar.gz", "tgz", "tar.bz2", "tbz2", "tar.xz", "txz"):
                mode = {
                    "tar": "r:",
                    "tar.gz": "r:gz",
                    "tgz": "r:gz",
                    "tar.bz2": "r:bz2",
                    "tbz2": "r:bz2",
                    "tar.xz": "r:xz",
                    "txz": "r:xz",
                }[src_ext]
                with tarfile.open(in_file, mode) as tf:
                    _safe_extract_tar(tf, stage_dir)
            else:
                # 7z or rar: use tar.exe (libarchive/bsdtar on Windows) or 7z CLI if installed
                extracted = False
                for cmd in (
                    ["7z", "x", "-y", f"-o{stage_dir}", str(in_file)],
                    ["tar", "-xf", str(in_file), "-C", str(stage_dir)],
                ):
                    try:
                        res = subprocess.run(cmd, capture_output=True, text=True, timeout=60, check=False, **hidden_subprocess_kwargs())
                        if res.returncode == 0 and any(stage_dir.rglob("*")):
                            extracted = True
                            break
                    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
                        continue
                if not extracted:
                    raise RuntimeError(
                        f"Could not extract '.{src_ext}' archive. Install 7-Zip (7z) on PATH for full .{src_ext} support."
                    )
        else:
            fname = safe_filename(original_filename or f"file.{src_ext}")
            (stage_dir / fname).write_bytes(content)

        if target_ext == "zip":
            with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                for p in sorted(stage_dir.rglob("*")):
                    if p.is_file():
                        zf.write(p, arcname=p.relative_to(stage_dir).as_posix())
        elif target_ext in ("tar", "tar.gz", "tar.bz2", "tar.xz"):
            wmode = {
                "tar": "w",
                "tar.gz": "w:gz",
                "tar.bz2": "w:bz2",
                "tar.xz": "w:xz",
            }[target_ext]
            with tarfile.open(out_path, wmode) as tf:
                for p in sorted(stage_dir.iterdir()):
                    tf.add(p, arcname=p.name)
        else:
            raise RuntimeError(f"Unsupported archive target format: .{target_ext}")


DATA_EXTENSIONS = {"csv", "xlsx", "json", "jsonl", "ndjson", "yaml", "yml", "toml", "xml"}


def _xml_element_to_obj(el: ET.Element) -> Any:
    children = list(el)
    if not children:
        text = (el.text or "").strip()
        if el.attrib:
            out = dict(el.attrib)
            if text:
                out["_text"] = text
            return out
        return text
    grouped: dict[str, list[Any]] = {}
    for ch in children:
        grouped.setdefault(ch.tag, []).append(_xml_element_to_obj(ch))
    res: dict[str, Any] = dict(el.attrib)
    for tag, vals in grouped.items():
        res[tag] = vals[0] if len(vals) == 1 else vals
    return res


def _obj_to_xml_element(tag: str, val: Any) -> ET.Element:
    safe_tag = re.sub(r"[^a-zA-Z0-9_.-]", "_", str(tag)) or "item"
    if safe_tag[0].isdigit():
        safe_tag = f"item_{safe_tag}"
    el = ET.Element(safe_tag)
    if isinstance(val, dict):
        for k, v in val.items():
            if isinstance(v, list):
                for item in v:
                    el.append(_obj_to_xml_element(str(k), item))
            else:
                el.append(_obj_to_xml_element(str(k), v))
    elif isinstance(val, list):
        for item in val:
            el.append(_obj_to_xml_element("item", item))
    elif val is not None:
        el.text = str(val)
    return el


def _toml_value(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        return repr(val)
    if isinstance(val, list):
        if all(not isinstance(x, dict) for x in val):
            return "[" + ", ".join(_toml_value(x) for x in val) + "]"
        return json.dumps(val)
    return json.dumps("" if val is None else str(val))


def _dump_toml(data: Any) -> str:
    root = data if isinstance(data, dict) else {"items": data if isinstance(data, list) else [data]}
    lines: list[str] = []
    tables: list[tuple[str, Any]] = []
    for k, v in root.items():
        key = k if re.match(r"^[A-Za-z0-9_-]+$", str(k)) else json.dumps(str(k))
        if isinstance(v, dict) or (isinstance(v, list) and any(isinstance(x, dict) for x in v)):
            tables.append((key, v))
        else:
            lines.append(f"{key} = {_toml_value(v)}")
    for key, v in tables:
        if isinstance(v, dict):
            lines.append(f"\n[{key}]")
            for sk, sv in v.items():
                skey = sk if re.match(r"^[A-Za-z0-9_-]+$", str(sk)) else json.dumps(str(sk))
                lines.append(f"{skey} = {_toml_value(sv)}")
        elif isinstance(v, list):
            for item in v:
                lines.append(f"\n[[{key}]]")
                if isinstance(item, dict):
                    for sk, sv in item.items():
                        skey = sk if re.match(r"^[A-Za-z0-9_-]+$", str(sk)) else json.dumps(str(sk))
                        lines.append(f"{skey} = {_toml_value(sv)}")
                else:
                    lines.append(f"value = {_toml_value(item)}")
    return "\n".join(lines).lstrip() + "\n"


def _read_xlsx_rows(content: bytes) -> list[dict[str, Any]]:
    with zipfile.ZipFile(io.BytesIO(content), "r") as zf:
        shared: list[str] = []
        if "xl/sharedStrings.xml" in zf.namelist():
            sroot = ET.fromstring(zf.read("xl/sharedStrings.xml"))
            for si in sroot.findall("{*}si"):
                shared.append("".join(t.text or "" for t in si.findall(".//{*}t")))
        sheet_names = sorted(n for n in zf.namelist() if n.startswith("xl/worksheets/sheet") and n.endswith(".xml"))
        if not sheet_names:
            return []
        wroot = ET.fromstring(zf.read(sheet_names[0]))
        raw_rows: list[list[str]] = []
        for row_el in wroot.findall(".//{*}sheetData/{*}row"):
            row_vals: list[str] = []
            for c_el in row_el.findall("{*}c"):
                ctype = c_el.attrib.get("t", "")
                val_el = c_el.find("{*}v")
                is_el = c_el.find("{*}is/{*}t")
                if is_el is not None:
                    row_vals.append(is_el.text or "")
                elif val_el is not None and val_el.text is not None:
                    if ctype == "s" and val_el.text.isdigit() and int(val_el.text) < len(shared):
                        row_vals.append(shared[int(val_el.text)])
                    else:
                        row_vals.append(val_el.text)
                else:
                    row_vals.append("")
            if any(v != "" for v in row_vals):
                raw_rows.append(row_vals)
        if not raw_rows:
            return []
        headers = [h or f"col_{i+1}" for i, h in enumerate(raw_rows[0])]
        return [
            {headers[i]: (r[i] if i < len(r) else "") for i in range(len(headers))}
            for r in raw_rows[1:]
        ]


def _load_structured_data(content: bytes, src_ext: str) -> Any:
    text = content.decode("utf-8", errors="replace").lstrip("\ufeff")
    if src_ext == "csv":
        return list(csv.DictReader(io.StringIO(text)))
    if src_ext == "xlsx":
        return _read_xlsx_rows(content)
    if src_ext == "json":
        return json.loads(text)
    if src_ext in ("jsonl", "ndjson"):
        return [json.loads(line) for line in text.splitlines() if line.strip()]
    if src_ext in ("yaml", "yml"):
        return yaml.safe_load(text)
    if src_ext == "toml":
        return tomllib.loads(text)
    if src_ext == "xml":
        root = ET.fromstring(text)
        obj = _xml_element_to_obj(root)
        if isinstance(obj, dict) and len(obj) == 1 and isinstance(next(iter(obj.values())), list):
            return next(iter(obj.values()))
        return obj
    raise RuntimeError(f"Unsupported structured data input: .{src_ext}")


def _to_rows(data: Any) -> tuple[list[str], list[list[Any]]]:
    if isinstance(data, dict) and len(data) == 1 and isinstance(next(iter(data.values())), list):
        data = next(iter(data.values()))
    if isinstance(data, list) and data and all(isinstance(r, dict) for r in data):
        keys: list[str] = []
        for r in data:
            for k in r.keys():
                if str(k) not in keys:
                    keys.append(str(k))
        rows = [[r.get(k, "") for k in keys] for r in data]
        return keys, rows
    if isinstance(data, dict):
        return ["Key", "Value"], [[k, json.dumps(v) if isinstance(v, (dict, list)) else v] for k, v in data.items()]
    if isinstance(data, list):
        return ["Value"], [[json.dumps(v) if isinstance(v, (dict, list)) else v] for v in data]
    return ["Value"], [[data]]


def convert_structured_data(content: bytes, src_ext: str, target: str, out_path: str) -> None:
    """Cross-convert between JSON, JSONL, YAML, TOML, XML, CSV, XLSX, HTML, and TXT."""
    if src_ext == "csv" and target == "xlsx":
        convert_csv_to_xlsx(content, out_path)
        return
    if src_ext == "csv" and target == "html":
        convert_csv_to_html(content, out_path)
        return

    data = _load_structured_data(content, src_ext)
    if target == "json":
        Path(out_path).write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")
    elif target in ("jsonl", "ndjson"):
        rows = data if isinstance(data, list) else [data]
        Path(out_path).write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n", encoding="utf-8")
    elif target in ("yaml", "yml"):
        Path(out_path).write_text(yaml.safe_dump(data, sort_keys=False, allow_unicode=True), encoding="utf-8")
    elif target == "toml":
        Path(out_path).write_text(_dump_toml(data), encoding="utf-8")
    elif target == "xml":
        root_el = _obj_to_xml_element("root", data)
        ET.indent(root_el, space="  ")
        Path(out_path).write_text('<?xml version="1.0" encoding="UTF-8"?>\n' + ET.tostring(root_el, encoding="unicode"), encoding="utf-8")
    elif target == "csv":
        headers, rows = _to_rows(data)
        buf = io.StringIO()
        writer = csv.writer(buf)
        writer.writerow(headers)
        writer.writerows(rows)
        Path(out_path).write_text(buf.getvalue(), encoding="utf-8")
    elif target == "xlsx":
        headers, rows = _to_rows(data)
        buf = io.StringIO()
        writer = csv.writer(buf)
        writer.writerow(headers)
        writer.writerows(rows)
        convert_csv_to_xlsx(buf.getvalue().encode("utf-8"), out_path)
    elif target == "html":
        headers, rows = _to_rows(data)
        buf = io.StringIO()
        writer = csv.writer(buf)
        writer.writerow(headers)
        writer.writerows(rows)
        convert_csv_to_html(buf.getvalue().encode("utf-8"), out_path)
    elif target == "txt":
        Path(out_path).write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")
    else:
        raise RuntimeError(f"Unsupported structured data target: .{target}")


def _fmt_ms(ms: int, sep: str = ",") -> str:
    ms = max(0, int(ms))
    h, rem = divmod(ms, 3600000)
    m, rem = divmod(rem, 60000)
    s, rem = divmod(rem, 1000)
    return f"{h:02d}:{m:02d}:{s:02d}{sep}{rem:03d}"


def _parse_ts_ms(ts: str) -> int:
    m = re.match(r"^\s*(\d+):(\d{2}):(\d{2})(?:[.,:](\d{1,3}))?\s*$", ts)
    if not m:
        return 0
    h, mn, sec = int(m.group(1)), int(m.group(2)), int(m.group(3))
    frac = m.group(4) or "0"
    ms = int(frac) * 10 if len(frac) == 2 else int(frac.ljust(3, "0")[:3])
    return ((h * 60 + mn) * 60 + sec) * 1000 + ms


def _parse_subtitles(content: bytes, src_ext: str) -> list[tuple[int, int, str]]:
    text = content.decode("utf-8", errors="replace").lstrip("\ufeff").replace("\r\n", "\n").replace("\r", "\n")
    cues: list[tuple[int, int, str]] = []
    if src_ext in ("srt", "vtt"):
        body = re.sub(r"^WEBVTT[^\n]*\n+", "", text, flags=re.I)
        for block in re.split(r"\n{2,}", body.strip()):
            lines = [ln for ln in block.split("\n") if ln.strip()]
            ts_idx = next((i for i, ln in enumerate(lines) if "-->" in ln), None)
            if ts_idx is None:
                continue
            parts = lines[ts_idx].split("-->")
            s_ms = _parse_ts_ms(parts[0].strip().split()[0])
            e_ms = _parse_ts_ms(parts[1].strip().split()[0])
            cue_txt = re.sub(r"<[^>]+>", "", "\n".join(lines[ts_idx + 1 :])).strip()
            if cue_txt:
                cues.append((s_ms, max(s_ms + 500, e_ms), cue_txt))
    elif src_ext in ("ass", "ssa"):
        s_idx, e_idx, t_idx, n_fields = 1, 2, 9, 10
        for line in text.split("\n"):
            if re.match(r"^Format\s*:", line, re.I):
                cols = [c.strip().lower() for c in line.split(":", 1)[1].split(",")]
                if {"start", "end", "text"}.issubset(cols):
                    s_idx, e_idx, t_idx, n_fields = cols.index("start"), cols.index("end"), cols.index("text"), len(cols)
            elif re.match(r"^Dialogue\s*:", line, re.I):
                parts = line.split(":", 1)[1].split(",", n_fields - 1)
                if len(parts) > max(s_idx, e_idx, t_idx):
                    s_ms, e_ms = _parse_ts_ms(parts[s_idx]), _parse_ts_ms(parts[e_idx])
                    txt = re.sub(r"\{[^}]*\}", "", parts[t_idx]).replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ").strip()
                    if txt:
                        cues.append((s_ms, max(s_ms + 500, e_ms), txt))
    elif src_ext in ("smi", "sami"):
        syncs = []
        for m in re.finditer(r"<SYNC\s+Start\s*=\s*(\d+)[^>]*>([\s\S]*?)(?=<SYNC\s+Start\s*=|</BODY>|$)", text, re.I):
            ms = int(m.group(1))
            txt = re.sub(r"<br\s*/?>", "\n", m.group(2), flags=re.I)
            txt = re.sub(r"<[^>]+>", "", txt).replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").strip()
            syncs.append((ms, txt))
        for i, (ms, txt) in enumerate(syncs):
            if txt:
                end_ms = syncs[i + 1][0] if i + 1 < len(syncs) else ms + 4000
                cues.append((ms, max(ms + 500, end_ms), txt))
    elif src_ext == "lrc":
        items = []
        for line in text.split("\n"):
            tags = list(re.finditer(r"\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]", line))
            if not tags:
                continue
            txt = re.sub(r"\[[^\]]+\]", "", line).strip()
            for t in tags:
                frac = t.group(3) or "0"
                ms_part = int(frac) * 10 if len(frac) == 2 else int(frac.ljust(3, "0")[:3])
                items.append(((int(t.group(1)) * 60 + int(t.group(2))) * 1000 + ms_part, txt))
        items.sort(key=lambda x: x[0])
        for i, (ms, txt) in enumerate(items):
            if txt:
                end_ms = items[i + 1][0] if i + 1 < len(items) else ms + 4000
                cues.append((ms, max(ms + 500, end_ms), txt))
    return cues


def convert_subtitles(content: bytes, src_ext: str, target: str, out_path: str) -> None:
    """Convert between SRT, VTT, ASS, SSA, SMI/SAMI, LRC, and TXT."""
    cues = _parse_subtitles(content, src_ext)
    if target == "srt":
        out = "\n\n".join(f"{i}\n{_fmt_ms(s, ',')} --> {_fmt_ms(e, ',')}\n{t}" for i, (s, e, t) in enumerate(cues, 1))
    elif target == "vtt":
        out = "WEBVTT\n\n" + "\n\n".join(f"{_fmt_ms(s, '.')} --> {_fmt_ms(e, '.')}\n{t}" for s, e, t in cues)
    elif target in ("ass", "ssa"):
        header = (
            "[Script Info]\nScriptType: v4.00+\n\n"
            "[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n"
            "Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,1,2,10,10,10,1\n\n"
            "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
        )
        def _ass_ts(ms: int) -> str:
            h, rem = divmod(ms, 3600000)
            m, rem = divmod(rem, 60000)
            s, rem = divmod(rem, 1000)
            return f"{h}:{m:02d}:{s:02d}.{rem // 10:02d}"
        lines = [f"Dialogue: 0,{_ass_ts(s)},{_ass_ts(e)},Default,,0,0,0,,{t.replace(chr(10), r'\\N')}" for s, e, t in cues]
        out = header + "\n".join(lines) + "\n"
    elif target in ("smi", "sami"):
        body = "\n".join(
            f'<SYNC Start={s}><P Class=ENCC>{t.replace(chr(10), "<br>")}</P>\n<SYNC Start={e}><P Class=ENCC>&nbsp;</P>'
            for s, e, t in cues
        )
        out = f"<SAMI>\n<BODY>\n{body}\n</BODY>\n</SAMI>\n"
    elif target == "lrc":
        lines = []
        for s, _e, t in cues:
            m, rem = divmod(s, 60000)
            sec, ms = divmod(rem, 1000)
            lines.append(f"[{m:02d}:{sec:02d}.{ms // 10:02d}] {t.replace(chr(10), ' ')}")
        out = "\n".join(lines) + "\n"
    else:
        out = "\n".join(t for _s, _e, t in cues) + "\n"
    Path(out_path).write_text(out, encoding="utf-8")


def convert_ebook_or_rtf(content: bytes, src_ext: str, target: str, out_path: str) -> None:
    """Convert EPUB or RTF documents to TXT, MD, HTML, or PDF."""
    if src_ext == "epub":
        parts: list[str] = []
        with zipfile.ZipFile(io.BytesIO(content), "r") as zf:
            html_files = sorted(n for n in zf.namelist() if n.lower().endswith((".xhtml", ".html", ".htm")))
            for name in html_files:
                raw_html = zf.read(name).decode("utf-8", errors="replace")
                cleaned = re.sub(r"<(script|style)[^>]*>[\s\S]*?</\1>", "", raw_html, flags=re.I)
                cleaned = re.sub(r"</?(p|div|h[1-6]|li|br)[^>]*>", "\n", cleaned, flags=re.I)
                cleaned = re.sub(r"<[^>]+>", "", cleaned)
                cleaned = re.sub(r"\n{3,}", "\n\n", cleaned).strip()
                if cleaned:
                    parts.append(cleaned)
        plain = "\n\n".join(parts)
    else:
        raw_rtf = content.decode("utf-8", errors="replace")
        plain = re.sub(r"\\par[d]?\b", "\n", raw_rtf)
        plain = re.sub(r"\\line\b", "\n", plain)
        plain = re.sub(r"\\tab\b", "\t", plain)
        plain = re.sub(r"\{\\[^{}]*\}", "", plain)
        plain = re.sub(r"\\[a-zA-Z]+-?\d* ?", "", plain)
        plain = plain.replace("{", "").replace("}", "")
        plain = re.sub(r"\n{3,}", "\n\n", plain).strip()

    if target == "pdf":
        convert_text_to_pdf(plain.encode("utf-8"), out_path)
    elif target == "html":
        convert_md_to_html(plain.encode("utf-8"), out_path)
    else:
        Path(out_path).write_text(plain, encoding="utf-8")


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
    stem, src_ext = _split_name_and_ext(clean_name)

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
        # 0. Archives (ZIP, TAR, TAR.GZ, TAR.BZ2, TAR.XZ, 7Z, RAR)
        if src_ext in ARCHIVE_EXTENSIONS or target in ARCHIVE_WRITE_TARGETS:
            convert_archive(content, src_ext, target, tmp_out_path, original_filename=clean_name)

        # 1. Media / Audio / Video (FFmpeg)
        elif src_ext in (
            "mp4", "mkv", "mov", "avi", "webm",
            "mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "wma",
        ) or (src_ext in ("gif", "apng") and target in ("mp4", "webm", "mov", "mkv", "avi", "gif", "apng")):
            convert_media(content, src_ext, target, bitrate=bitrate or "192k", out_path=tmp_out_path)

        # 2. Spreadsheets & Structured Data (JSON, JSONL, YAML, TOML, XML, CSV, XLSX)
        elif src_ext in DATA_EXTENSIONS:
            convert_structured_data(content, src_ext, target, tmp_out_path)

        # 2b. Subtitles (SRT, VTT, ASS, SSA, SMI/SAMI, LRC)
        elif src_ext in SUBTITLE_EXTENSIONS:
            convert_subtitles(content, src_ext, target, tmp_out_path)

        # 2c. E-Books & Rich Text (EPUB, RTF)
        elif src_ext in EBOOK_EXTENSIONS:
            convert_ebook_or_rtf(content, src_ext, target, tmp_out_path)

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

        elif src_ext in ("png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif", "apng", "ico"):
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
    batch_name = "FastMojo_Batch_Converted.zip"
    zip_path = CONVERT_DIR / batch_name
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED) as zf:
        if filenames:
            for fn in filenames:
                clean = safe_filename(fn)
                if clean == batch_name:
                    continue
                fp = safe_resolve(CONVERT_DIR, clean)
                if fp.exists() and fp.is_file():
                    zf.write(fp, arcname=clean)
        else:
            for fp in CONVERT_DIR.iterdir():
                if fp.is_file() and fp.name != batch_name and not fp.name.startswith("."):
                    zf.write(fp, arcname=fp.name)
    return zip_path


def list_converted_files() -> list[dict[str, Any]]:
    """List converted documents stored in ``CONVERT_DIR`` sorted newest first."""
    if not CONVERT_DIR.exists():
        return []
    files = [
        p
        for p in CONVERT_DIR.iterdir()
        if p.is_file() and not p.name.startswith(".") and p.name != "FastMojo_Batch_Converted.zip"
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


def get_converted_file_response(filename: str, inline: bool = False) -> FileResponse:
    """Return a download or inline preview response for a converted document."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(CONVERT_DIR, clean_name)
    if not file_path.exists():
        legacy_path = safe_resolve(UPLOAD_DIR, clean_name)
        if legacy_path.exists() and legacy_path.is_file():
            file_path = legacy_path
        else:
            raise HTTPException(status_code=404, detail="Converted file not found")
    if inline:
        ext = file_path.suffix.lower()
        mime_map = {
            ".pdf": "application/pdf",
            ".png": "image/png",
            ".jpg": "image/jpeg",
            ".jpeg": "image/jpeg",
            ".webp": "image/webp",
            ".gif": "image/gif",
            ".svg": "image/svg+xml",
            ".mp4": "video/mp4",
            ".webm": "video/webm",
            ".mp3": "audio/mpeg",
            ".wav": "audio/wav",
            ".ogg": "audio/ogg",
            ".opus": "audio/opus",
            ".txt": "text/plain; charset=utf-8",
            ".html": "text/html; charset=utf-8",
        }
        return FileResponse(
            file_path,
            media_type=mime_map.get(ext, "application/octet-stream"),
            content_disposition_type="inline",
        )
    return FileResponse(file_path, filename=clean_name, media_type="application/octet-stream")


def delete_converted_file(filename: str) -> str:
    """Delete a converted file from ``CONVERT_DIR``."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(CONVERT_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="Converted file not found")
    file_path.unlink()
    return clean_name
