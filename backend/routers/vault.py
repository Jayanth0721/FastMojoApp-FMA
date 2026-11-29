"""Knowledge Vault API endpoints."""

from fastapi import APIRouter, Body, Form

from backend.services.vault import (
    create_vault_item,
    delete_vault_item,
    list_vault_tree,
    read_keep_notes,
    read_vault_note,
    rename_vault_item,
    save_keep_notes,
    write_vault_note,
)

router = APIRouter()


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


@router.get("/api/vault/keep")
def vault_keep_list() -> list:
    return read_keep_notes()


@router.post("/api/vault/keep")
def vault_keep_save(notes: list = Body(...)) -> dict:
    saved = save_keep_notes(notes)
    return {"success": True, "notes": saved}
