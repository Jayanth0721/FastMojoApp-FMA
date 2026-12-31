"""Knowledge Vault API endpoints."""

from fastapi import APIRouter, Body, Depends, File, Form, HTTPException, Request, UploadFile
from fastapi.responses import Response

from backend.routers.fs_manager import _require_local
from backend.services.security import (
    MAX_VAULT_FOLDER_BYTES,
    MAX_VAULT_IMPORT_BYTES,
    read_upload_bounded,
)
from backend.services.vault import (
    create_vault_item,
    delete_vault_item,
    list_note_snapshots,
    list_vault_tree,
    read_keep_notes,
    read_vault_note,
    rename_vault_item,
    restore_note_snapshot,
    save_keep_notes,
    search_vault_notes,
    write_vault_note,
)
from backend.services.vault_extras import (
    apply_vault_template,
    ask_vault_ai,
    export_vault_note,
    import_vault_bundle,
    list_vault_tags,
    list_vault_templates,
    open_or_create_daily_note,
)


def _require_local_dep(request: Request) -> None:
    _require_local(request)


router = APIRouter(dependencies=[Depends(_require_local_dep)])


@router.get("/api/vault/list")
def vault_list() -> list:
    return list_vault_tree()


@router.get("/api/vault/read")
def vault_read(path: str) -> dict:
    return read_vault_note(path)


@router.post("/api/vault/create")
def vault_create(
    path: str = Form(...),
    content: str = Form(""),
    type: str = Form("file"),
) -> dict:
    created = create_vault_item(path, content, type)
    return {"success": True, "path": created}


@router.post("/api/vault/write")
def vault_write(
    path: str = Form(...),
    content: str = Form(...),
) -> dict:
    saved = write_vault_note(path, content)
    return {"success": True, "path": saved}


@router.post("/api/vault/rename")
def vault_rename(
    oldPath: str = Form(...),
    newPath: str = Form(...),
) -> dict:
    renamed = rename_vault_item(oldPath, newPath)
    return {"success": True, "path": renamed}


@router.post("/api/vault/delete")
def vault_delete(path: str = Form(...)) -> dict:
    delete_vault_item(path)
    return {"success": True}


@router.get("/api/vault/search")
def vault_search(q: str = "", limit: int = 25) -> dict:
    return {"results": search_vault_notes(q, limit=limit)}


@router.get("/api/vault/snapshots")
def vault_snapshots(path: str) -> dict:
    return {"snapshots": list_note_snapshots(path)}


@router.post("/api/vault/snapshots/restore")
def vault_snapshot_restore(path: str = Form(...), snapId: str = Form(...)) -> dict:
    return {"success": True, **restore_note_snapshot(path, snapId)}


@router.get("/api/vault/keep")
def vault_keep_list() -> list:
    return read_keep_notes()


@router.post("/api/vault/keep")
def vault_keep_save(notes: list = Body(...)) -> dict:
    saved = save_keep_notes(notes)
    return {"success": True, "notes": saved}


@router.get("/api/vault/tags")
def vault_tags() -> dict:
    return {"tags": list_vault_tags()}


@router.post("/api/vault/daily")
def vault_daily(date: str = Form("")) -> dict:
    return open_or_create_daily_note(date or None)


@router.get("/api/vault/templates")
def vault_templates() -> dict:
    return {"templates": list_vault_templates()}


@router.post("/api/vault/templates/apply")
def vault_template_apply(
    templateId: str = Form(...),
    title: str = Form(""),
    path: str = Form(""),
) -> dict:
    return {"success": True, **apply_vault_template(templateId, title, path)}


@router.get("/api/vault/export")
def vault_export(path: str, format: str = "html") -> Response:
    filename, media_type, payload = export_vault_note(path, fmt=format)
    return Response(
        content=payload,
        media_type=media_type,
        headers={"Content-Disposition": f'attachment; filename="{filename}"'},
    )


@router.post("/api/vault/import")
async def vault_import(file: UploadFile = File(...), folder: str = Form("Imported")) -> dict:
    if len((folder or "").encode("utf-8")) > MAX_VAULT_FOLDER_BYTES:
        raise HTTPException(status_code=413, detail="Folder field exceeds 4 KiB limit")
    raw = await read_upload_bounded(file, MAX_VAULT_IMPORT_BYTES, "Import bundle")
    return {"success": True, **import_vault_bundle(file.filename or "note.md", raw, folder=folder)}


@router.post("/api/vault/ai/ask")
def vault_ai_ask(
    prompt: str = Form(...),
    notePath: str = Form(""),
    model: str = Form(""),
) -> dict:
    return ask_vault_ai(prompt, note_path=notePath, model=model)
