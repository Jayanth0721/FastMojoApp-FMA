"""Media library API and byte-range streaming endpoints."""

from fastapi import APIRouter, File, Form, Request, UploadFile

from backend.services.media import (
    build_media_response,
    delete_media_file,
    list_media_files,
    rename_media_file,
    save_uploaded_media,
)

router = APIRouter()


@router.post("/api/media/upload")
async def upload_media(files: list[UploadFile] = File(...)) -> dict:
    uploaded = await save_uploaded_media(files)
    return {"files": uploaded}


@router.get("/api/media/list")
def list_media() -> dict:
    return list_media_files()


@router.get("/uploads/{filename}")
def serve_media(filename: str, request: Request):
    return build_media_response(filename, request)


@router.delete("/api/media/delete/{filename}")
def delete_media(filename: str) -> dict:
    removed = delete_media_file(filename)
    return {"success": True, "filename": removed}


@router.post("/api/media/rename/{old_name}")
def rename_media(old_name: str, new_name: str = Form(...)) -> dict:
    old_clean, new_clean = rename_media_file(old_name, new_name)
    return {"success": True, "old_name": old_clean, "new_name": new_clean}
