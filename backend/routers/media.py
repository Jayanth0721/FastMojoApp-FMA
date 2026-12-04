"""Media library API and byte-range streaming endpoints."""

from fastapi import APIRouter, File, Form, Request, UploadFile

from backend.services.media import (
    build_media_response,
    delete_media_file,
    list_media_files,
    probe_audio_tracks,
    rename_media_file,
    save_uploaded_media,
    trim_media_clip,
)

router = APIRouter()


@router.post("/api/media/upload")
async def upload_media(files: list[UploadFile] = File(...)) -> dict:
    uploaded = await save_uploaded_media(files)
    return {"files": uploaded}


@router.get("/api/media/list")
def list_media() -> dict:
    return list_media_files()


@router.get("/api/media/tracks/{filename}")
def get_media_tracks(filename: str) -> dict:
    return {"filename": filename, "tracks": probe_audio_tracks(filename)}


@router.get("/uploads/{filename}")
def serve_media(filename: str, request: Request, audio_track: int | None = None):
    return build_media_response(filename, request, audio_track=audio_track)


@router.delete("/api/media/delete/{filename}")
def delete_media(filename: str) -> dict:
    removed = delete_media_file(filename)
    return {"success": True, "filename": removed}


@router.post("/api/media/rename/{old_name}")
def rename_media(old_name: str, new_name: str = Form(...)) -> dict:
    old_clean, new_clean = rename_media_file(old_name, new_name)
    return {"success": True, "old_name": old_clean, "new_name": new_clean}


@router.post("/api/media/trim")
def trim_media_endpoint(
    filename: str = Form(...),
    source_area: str = Form("uploads"),
    start_sec: float = Form(0.0),
    end_sec: float = Form(10.0),
    output_name: str = Form(""),
) -> dict:
    try:
        return trim_media_clip(
            filename=filename,
            source_area=source_area,
            start_sec=start_sec,
            end_sec=end_sec,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}
