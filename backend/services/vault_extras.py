"""Extended Knowledge Vault capabilities: tags, daily notes, templates, export/import, and optional Ollama RAG."""

from __future__ import annotations

import html as html_lib
import io
import re
import zipfile
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import httpx
import markdown as md_lib
from fastapi import HTTPException

from backend.config import safe_filename, safe_resolve
from backend.services.security import MAX_VAULT_FOLDER_BYTES, MAX_VAULT_IMPORT_BYTES
from backend.services.storage_db import get_settings, publish_event
import backend.services.vault as vault_svc
from backend.services.vault import (
    ALLOWED_NOTE_EXTS,
    read_vault_note,
    search_vault_notes,
    write_vault_note,
)

MAX_ZIP_ENTRIES = 500
MAX_ZIP_ENTRY_BYTES = 10 * 1024 * 1024
MAX_ZIP_TOTAL_BYTES = 50 * 1024 * 1024
MAX_ENEX_NOTES = 1000

_FRONTMATTER_RE = re.compile(r"\A---\s*\r?\n(.*?)\r?\n---\s*(?:\r?\n|$)", re.DOTALL)
_INLINE_TAG_RE = re.compile(r"(?:^|\s)#([A-Za-z][A-Za-z0-9_-]{1,39})\b")
_NOTION_UUID_RE = re.compile(r"\s+[0-9a-fA-F]{32}(?=\.[^.]+$|$)")

BUILTIN_TEMPLATES: list[dict[str, str]] = [
    {
        "id": "meeting",
        "name": "Meeting Notes",
        "description": "Agenda, attendees, discussion points, and action items",
        "body": (
            "---\ntags: [meeting]\ndate: {{date}}\n---\n\n"
            "# {{title}}\n\n"
            "**Date:** {{date}}\n"
            "**Attendees:** \n\n"
            "## Agenda\n- \n\n"
            "## Notes\n- \n\n"
            "## Action Items\n- [ ] \n"
        ),
    },
    {
        "id": "project",
        "name": "Project Brief",
        "description": "Goal, scope, milestones, and risks",
        "body": (
            "---\ntags: [project]\ndate: {{date}}\n---\n\n"
            "# {{title}}\n\n"
            "## Objective\n\n"
            "## Scope & Deliverables\n- \n\n"
            "## Milestones\n- [ ] Phase 1 — \n- [ ] Phase 2 — \n\n"
            "## Open Questions\n- \n"
        ),
    },
    {
        "id": "checklist",
        "name": "Daily Checklist",
        "description": "Priorities, tasks, and end-of-day wrap-up",
        "body": (
            "---\ntags: [checklist, daily]\ndate: {{date}}\n---\n\n"
            "# {{title}}\n\n"
            "## Top Priorities\n- [ ] \n- [ ] \n\n"
            "## Tasks\n- [ ] \n\n"
            "## Wrap-Up\n- \n"
        ),
    },
    {
        "id": "research",
        "name": "Research Summary",
        "description": "Source notes, key findings, and references",
        "body": (
            "---\ntags: [research]\ndate: {{date}}\n---\n\n"
            "# {{title}}\n\n"
            "## Key Question\n\n"
            "## Findings\n- \n\n"
            "## Sources\n- \n"
        ),
    },
]


def _extract_tags(text: str) -> set[str]:
    tags: set[str] = set()
    fm = _FRONTMATTER_RE.match(text)
    if fm:
        block = fm.group(1)
        for line in block.splitlines():
            stripped = line.strip()
            if stripped.lower().startswith("tags:"):
                rest = stripped[5:].strip().strip("[]")
                for part in rest.split(","):
                    cleaned = part.strip().strip("\"'#").lower()
                    if cleaned:
                        tags.add(cleaned)
            elif stripped.startswith("- ") and "tags:" in block.lower():
                cleaned = stripped[2:].strip().strip("\"'#").lower()
                if cleaned and " " not in cleaned:
                    tags.add(cleaned)

    for m in _INLINE_TAG_RE.finditer(text):
        tags.add(m.group(1).lower())
    return tags


def list_vault_tags() -> list[dict[str, Any]]:
    """Scan all vault notes and aggregate frontmatter + inline #tags."""
    if not vault_svc.VAULT_DIR.exists():
        return []
    tag_map: dict[str, list[str]] = {}
    for entry in vault_svc.VAULT_DIR.rglob("*"):
        if not entry.is_file():
            continue
        rel = entry.relative_to(vault_svc.VAULT_DIR)
        if any(part.startswith(".") for part in rel.parts):
            continue
        rel_posix = rel.as_posix()
        if not rel_posix.lower().endswith(ALLOWED_NOTE_EXTS):
            continue
        try:
            text = entry.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for tag in _extract_tags(text):
            tag_map.setdefault(tag, []).append(rel_posix)

    return [
        {"tag": tag, "count": len(paths), "paths": sorted(paths)}
        for tag, paths in sorted(tag_map.items(), key=lambda kv: (-len(kv[1]), kv[0]))
    ]


def open_or_create_daily_note(date_str: str | None = None) -> dict[str, Any]:
    """Open today's daily note (`Daily/YYYY-MM-DD.md`), creating it if absent."""
    today = (date_str or "").strip() or datetime.now().strftime("%Y-%m-%d")
    if not re.match(r"^\d{4}-\d{2}-\d{2}$", today):
        raise HTTPException(status_code=400, detail="Date must use YYYY-MM-DD format")
    rel_path = f"Daily/{today}.md"
    target = safe_resolve(vault_svc.VAULT_DIR, rel_path)
    created = False
    if not target.exists():
        template = (
            f"---\ntags: [daily]\ndate: {today}\n---\n\n"
            f"# Daily Note — {today}\n\n"
            "## Focus\n- [ ] \n\n"
            "## Log\n- \n"
        )
        write_vault_note(rel_path, template)
        created = True
        publish_event("vault.daily_created", {"path": rel_path})
    return {"path": rel_path, "content": read_vault_note(rel_path)["content"], "created": created}


def list_vault_templates() -> list[dict[str, str]]:
    """Return built-in Markdown note templates."""
    return [
        {"id": t["id"], "name": t["name"], "description": t["description"]}
        for t in BUILTIN_TEMPLATES
    ]


def apply_vault_template(template_id: str, title: str, target_path: str = "") -> dict[str, str]:
    """Create a note from a built-in template with placeholder substitution."""
    tpl = next((t for t in BUILTIN_TEMPLATES if t["id"] == template_id), None)
    if tpl is None:
        raise HTTPException(status_code=404, detail=f"Unknown template: {template_id}")
    clean_title = (title or tpl["name"]).strip()
    today = datetime.now().strftime("%Y-%m-%d")
    body = tpl["body"].replace("{{title}}", clean_title).replace("{{date}}", today)
    raw_path = (target_path or "").strip()
    if not raw_path:
        slug = re.sub(r"[^A-Za-z0-9_-]+", "_", clean_title).strip("_") or tpl["id"]
        raw_path = f"{slug}.md"
    saved_path = write_vault_note(raw_path, body)
    publish_event("vault.template_applied", {"path": saved_path, "template": template_id})
    return {"path": saved_path, "content": body}


def export_vault_note(path: str, fmt: str = "html") -> tuple[str, str, bytes]:
    """Export a vault note to self-contained HTML or PDF."""
    raw = read_vault_note(path)["content"]
    stem = Path(path).stem or "note"
    clean_fmt = (fmt or "html").strip().lower()

    # Strip optional YAML frontmatter before rendering body
    body_md = _FRONTMATTER_RE.sub("", raw, count=1)
    rendered_html = md_lib.markdown(body_md, extensions=["fenced_code", "tables"])
    full_html = (
        "<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'>"
        f"<title>{html_lib.escape(stem)}</title>"
        "<style>body{font-family:system-ui,-apple-system,sans-serif;max-width:760px;"
        "margin:36px auto;padding:0 20px;line-height:1.6;color:#111827;}"
        "pre,code{background:#f3f4f6;border-radius:4px;padding:2px 5px;}"
        "pre{padding:12px;overflow-x:auto;}table{border-collapse:collapse;width:100%;}"
        "th,td{border:1px solid #d1d5db;padding:6px 10px;text-align:left;}</style>"
        f"</head><body>{rendered_html}</body></html>"
    )

    if clean_fmt == "html":
        return f"{stem}.html", "text/html; charset=utf-8", full_html.encode("utf-8")

    if clean_fmt == "pdf":
        import fitz  # PyMuPDF

        story = fitz.Story(html=full_html)
        mediabox = fitz.paper_rect("a4")
        where = mediabox + (36, 36, -36, -36)
        buf = io.BytesIO()
        writer = fitz.DocumentWriter(buf)
        more = True
        while more:
            dev = writer.begin_page(mediabox)
            more, _ = story.place(where)
            story.draw(dev, None)
            writer.end_page()
        writer.close()
        return f"{stem}.pdf", "application/pdf", buf.getvalue()

    raise HTTPException(status_code=400, detail="Supported export formats: html, pdf")


def _enml_to_markdown(enml: str) -> str:
    text = re.sub(r"<br\s*/?>", "\n", enml, flags=re.IGNORECASE)
    text = re.sub(r"</(p|div|li|h[1-6])>", "\n", text, flags=re.IGNORECASE)
    text = re.sub(r"<li[^>]*>", "- ", text, flags=re.IGNORECASE)
    text = re.sub(r"<[^>]+>", "", text)
    return html_lib.unescape(text).strip()


def _sanitize_import_folder(folder: str) -> str:
    cleaned = (folder or "").replace("\\", "/").strip().strip("/")
    if not cleaned:
        return "Imported"
    parts = [part for part in cleaned.split("/") if part]
    if not parts or any(part in (".", "..") or part.startswith(".") for part in parts):
        raise HTTPException(status_code=400, detail="Invalid import folder")
    return "/".join(parts)


def import_vault_bundle(filename: str, raw_bytes: bytes, folder: str = "Imported") -> dict[str, Any]:
    """Import Markdown/Text, Notion ZIP export, or Evernote ENEX XML into VAULT_DIR."""
    if len(raw_bytes) > MAX_VAULT_IMPORT_BYTES:
        raise HTTPException(status_code=413, detail="Import bundle exceeds 25 MiB limit")
    if len((folder or "").encode("utf-8")) > MAX_VAULT_FOLDER_BYTES:
        raise HTTPException(status_code=413, detail="Folder field exceeds 4 KiB limit")
    clean_folder = _sanitize_import_folder(folder)
    ext = Path(filename or "").suffix.lower()
    imported: list[str] = []

    if ext in ALLOWED_NOTE_EXTS:
        safe_name = safe_filename(Path(filename or "note.md").name)
        text = raw_bytes.decode("utf-8", errors="ignore")
        saved = write_vault_note(f"{clean_folder}/{safe_name}", text)
        imported.append(saved)
    elif ext == ".zip":
        try:
            zf = zipfile.ZipFile(io.BytesIO(raw_bytes), "r")
        except zipfile.BadZipFile as exc:
            raise HTTPException(status_code=400, detail="Invalid ZIP archive") from exc
        with zf:
            infos = zf.infolist()
            if len(infos) > MAX_ZIP_ENTRIES:
                raise HTTPException(status_code=413, detail="ZIP archive has too many entries")
            total_extracted = 0
            for info in infos:
                if info.is_dir():
                    continue
                inner = info.filename.replace("\\", "/").lstrip("/")
                if not inner.lower().endswith(ALLOWED_NOTE_EXTS):
                    continue
                parts = [part for part in inner.split("/") if part]
                if not parts or any(part in (".", "..") or part.startswith(".") for part in parts):
                    continue
                # Strip Notion 32-hex UUIDs from folder/file names
                cleaned_parts = [_NOTION_UUID_RE.sub("", part).strip() or "note" for part in parts]
                rel = "/".join(cleaned_parts)
                remaining = MAX_ZIP_TOTAL_BYTES - total_extracted
                per_entry_cap = min(remaining, MAX_ZIP_ENTRY_BYTES)
                if per_entry_cap <= 0:
                    raise HTTPException(status_code=413, detail="ZIP extraction exceeds 50 MiB total limit")
                if info.file_size > per_entry_cap:
                    msg = (
                        "ZIP extraction exceeds 50 MiB total limit"
                        if per_entry_cap < MAX_ZIP_ENTRY_BYTES
                        else "ZIP entry exceeds 10 MiB limit"
                    )
                    raise HTTPException(status_code=413, detail=msg)
                with zf.open(info) as member:
                    data = member.read(per_entry_cap + 1)
                if len(data) > per_entry_cap:
                    msg = (
                        "ZIP extraction exceeds 50 MiB total limit"
                        if per_entry_cap < MAX_ZIP_ENTRY_BYTES
                        else "ZIP entry exceeds 10 MiB limit"
                    )
                    raise HTTPException(status_code=413, detail=msg)
                total_extracted += len(data)
                text = data.decode("utf-8", errors="ignore")
                saved = write_vault_note(f"{clean_folder}/{rel}", text)
                imported.append(saved)
    elif ext == ".enex":
        raw_text = raw_bytes.decode("utf-8", errors="ignore")
        if re.search(r"<!\s*(?:DOCTYPE|ENTITY)", raw_text, flags=re.IGNORECASE):
            raise HTTPException(status_code=400, detail="DTD and entity declarations are not allowed")
        try:
            root = ET.fromstring(raw_text)
        except ET.ParseError as exc:
            raise HTTPException(status_code=400, detail="Invalid ENEX XML") from exc
        notes = root.findall(".//note")
        if len(notes) > MAX_ENEX_NOTES:
            raise HTTPException(status_code=413, detail="ENEX export has too many notes")
        for idx, note_el in enumerate(notes, start=1):
            title_txt = (note_el.findtext("title") or f"Evernote_Note_{idx}").strip()
            content_raw = note_el.findtext("content") or ""
            tags = [t.text.strip() for t in note_el.findall("tag") if t.text and t.text.strip()]
            body_md = _enml_to_markdown(content_raw)
            frontmatter = f"---\ntags: [{', '.join(tags)}]\n---\n\n" if tags else ""
            full_md = f"{frontmatter}# {title_txt}\n\n{body_md}\n"
            slug = re.sub(r"[^A-Za-z0-9_ -]+", "_", title_txt).strip() or f"note_{idx}"
            saved = write_vault_note(f"{clean_folder}/{slug}.md", full_md)
            imported.append(saved)
    else:
        raise HTTPException(status_code=400, detail="Supported import types: .md, .txt, .zip (Notion/Markdown), .enex (Evernote)")

    if imported:
        publish_event("vault.imported", {"count": len(imported)})
    return {"imported": imported, "count": len(imported)}


def ask_vault_ai(prompt: str, note_path: str = "", model: str = "") -> dict[str, Any]:
    """Query local Ollama using active note + top Vault search hits as RAG context."""
    q = (prompt or "").strip()
    if not q:
        raise HTTPException(status_code=400, detail="Prompt is required")

    settings = get_settings()
    ollama_url = str(settings.get("ollama_url") or "http://127.0.0.1:11434").rstrip("/")
    target_model = (model or str(settings.get("ollama_model") or "llama3.2")).strip()

    sources: list[str] = []
    context_chunks: list[str] = []
    if note_path:
        try:
            active_text = read_vault_note(note_path)["content"][:4000]
            sources.append(note_path)
            context_chunks.append(f"### Active Note ({note_path})\n{active_text}")
        except HTTPException:
            pass

    for hit in search_vault_notes(q, limit=3):
        if hit["path"] not in sources:
            sources.append(hit["path"])
            context_chunks.append(f"### {hit['path']}\n{hit['snippet']}")

    rag_prompt = (
        "You are a concise local Knowledge Vault assistant. Answer using the provided notes when relevant.\n\n"
        + ("\n\n".join(context_chunks) if context_chunks else "(No matching notes)")
        + f"\n\nQuestion: {q}"
    )

    try:
        resp = httpx.post(
            f"{ollama_url}/api/generate",
            json={"model": target_model, "prompt": rag_prompt, "stream": False},
            timeout=25.0,
        )
        resp.raise_for_status()
        data = resp.json()
        return {
            "available": True,
            "model": target_model,
            "answer": str(data.get("response", "")).strip(),
            "sources": sources,
        }
    except Exception as exc:
        return {
            "available": False,
            "model": target_model,
            "answer": f"Local Ollama not reachable at {ollama_url} ({exc}). Start Ollama locally to enable AI RAG.",
            "sources": sources,
        }
