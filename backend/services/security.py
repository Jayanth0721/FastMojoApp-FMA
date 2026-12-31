"""Shared upload size limits and bounded multipart readers for API endpoints."""

from __future__ import annotations

from fastapi import HTTPException, UploadFile

# Keep these limits in sync with android/core-rs/src/.
MAX_MEDIA_UPLOAD_BYTES = 16 * 1024 * 1024 * 1024
MAX_CONVERT_BYTES = 250 * 1024 * 1024
MAX_PDF_UPLOAD_BYTES = 100 * 1024 * 1024
MAX_PDF_TEXT_FIELD_BYTES = 4 * 1024 * 1024
MAX_PDF_FIELDS = 64
MAX_PDF_MULTI_FILES = 64
MAX_VAULT_IMPORT_BYTES = 25 * 1024 * 1024
MAX_VAULT_FOLDER_BYTES = 4 * 1024
MAX_UPDATE_DOWNLOAD_BYTES = 512 * 1024 * 1024
UPLOAD_CHUNK_BYTES = 1024 * 1024


def _format_limit(limit: int) -> str:
    if limit % (1024 * 1024) == 0:
        return f"{limit // (1024 * 1024)} MiB"
    if limit % 1024 == 0:
        return f"{limit // 1024} KiB"
    return f"{limit} bytes"


def _too_large(label: str, limit: int) -> HTTPException:
    return HTTPException(
        status_code=413,
        detail=f"{label} exceeds {_format_limit(limit)} limit",
    )


async def read_upload_bounded(
    upload: UploadFile,
    max_bytes: int,
    label: str = "Upload",
) -> bytes:
    """Read an uploaded file in bounded chunks, raising HTTP 413 once over ``max_bytes``."""
    chunks: list[bytes] = []
    total = 0
    while True:
        chunk = await upload.read(UPLOAD_CHUNK_BYTES)
        if not chunk:
            break
        total += len(chunk)
        if total > max_bytes:
            raise _too_large(label, max_bytes)
        chunks.append(chunk)
    return b"".join(chunks)


async def read_uploads_bounded(
    uploads: list[UploadFile],
    max_bytes: int,
    label: str = "Upload",
    max_files: int = MAX_PDF_MULTI_FILES,
) -> list[bytes]:
    """Read multiple uploads while enforcing a per-file count and combined byte budget."""
    if len(uploads) > max_files:
        raise HTTPException(
            status_code=413,
            detail=f"Too many uploaded files (max {max_files})",
        )
    results: list[bytes] = []
    remaining = max_bytes
    for upload in uploads:
        if remaining < 0:
            raise _too_large(label, max_bytes)
        chunks: list[bytes] = []
        file_total = 0
        while True:
            chunk = await upload.read(UPLOAD_CHUNK_BYTES)
            if not chunk:
                break
            file_total += len(chunk)
            if file_total > remaining:
                raise _too_large(label, max_bytes)
            chunks.append(chunk)
        remaining -= file_total
        results.append(b"".join(chunks))
    return results
