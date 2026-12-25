"""Document conversion API endpoints."""

from typing import Optional
from fastapi import APIRouter, File, Form, UploadFile
from fastapi.responses import FileResponse

from backend.services.converter import (
    SUPPORTED_FORMATS,
    convert_uploaded_document,
    create_batch_zip,
    delete_converted_file,
    get_converted_file_response,
    get_supported_target_formats,
    list_converted_files,
)
from backend.services.jobs import cancel_job, get_job_status, submit_convert_job

router = APIRouter()


@router.post("/api/convert")
async def convert_file(
    file: UploadFile = File(...),
    target_format: Optional[str] = Form(None),
    quality: Optional[int] = Form(None),
    scale: Optional[int] = Form(None),
    bitrate: Optional[str] = Form(None),
) -> dict:
    if not file.filename:
        return {"success": False, "error": "No file uploaded."}
    content = await file.read()
    return convert_uploaded_document(
        file.filename,
        content,
        target_format=target_format,
        quality=quality,
        scale=scale,
        bitrate=bitrate,
    )


@router.get("/api/convert/formats")
def convert_formats() -> dict:
    return {
        "formats": {k: get_supported_target_formats(k) for k in SUPPORTED_FORMATS}
    }


@router.get("/api/convert/list")
def convert_list() -> dict:
    return {"files": list_converted_files()}


@router.get("/api/convert/batch-zip")
def download_batch_zip():
    """Create and return a zip containing all converted files."""
    zip_path = create_batch_zip()
    return FileResponse(
        zip_path,
        filename="FastMojo_Batch_Converted.zip",
        media_type="application/zip",
    )


@router.get("/api/convert/download/{filename}")
def download_converted(filename: str):
    return get_converted_file_response(filename)


@router.delete("/api/convert/delete/{filename}")
def delete_converted(filename: str) -> dict:
    removed = delete_converted_file(filename)
    return {"success": True, "filename": removed}


@router.post("/api/convert/jobs")
async def create_convert_job(
    file: UploadFile = File(...),
    target_format: Optional[str] = Form(None),
    quality: Optional[int] = Form(None),
    scale: Optional[int] = Form(None),
    bitrate: Optional[str] = Form(None),
) -> dict:
    if not file.filename:
        return {"success": False, "error": "No file uploaded."}
    content = await file.read()
    return submit_convert_job(
        file.filename,
        content,
        target_format=target_format,
        quality=quality,
        scale=scale,
        bitrate=bitrate,
    )


@router.get("/api/convert/jobs/{job_id}")
def read_convert_job(job_id: str) -> dict:
    return get_job_status(job_id)


@router.post("/api/convert/jobs/{job_id}/cancel")
def cancel_convert_job(job_id: str) -> dict:
    return cancel_job(job_id)
