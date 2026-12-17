"""FastAPI routes for direct Wi-Fi LAN File Transfer (QR / 6-digit PIN)."""

from __future__ import annotations

from fastapi import APIRouter, File, HTTPException, Query, Request, UploadFile
from fastapi.responses import FileResponse
from pydantic import BaseModel, Field

from backend.services import transfer as transfer_svc

router = APIRouter(prefix="/api/transfer", tags=["transfer"])


class TransferCreateRequest(BaseModel):
    files: list[str] = Field(default_factory=list)


class TransferJoinRequest(BaseModel):
    pin: str = ""
    token: str = ""


def _is_loopback(request: Request) -> bool:
    host = request.client.host if request.client else ""
    return host in ("127.0.0.1", "::1", "localhost", "testclient")


def _extract_token(request: Request, tk: str = "") -> str:
    return (tk or request.headers.get("x-transfer-token") or "").strip()


@router.post("/create")
def create_transfer(request: Request, body: TransferCreateRequest | None = None):
    if not _is_loopback(request):
        raise HTTPException(status_code=403, detail="Only the host device can start a transfer session")
    attach = body.files if body else []
    return transfer_svc.create_transfer_session(
        host_header=request.headers.get("host", ""),
        attach_files=attach,
    )


@router.get("/{session_id}/info")
def transfer_info(request: Request, session_id: str, tk: str = Query(default="")):
    return transfer_svc.get_transfer_info(session_id, token=_extract_token(request, tk))


@router.post("/{session_id}/join")
def join_transfer(session_id: str, body: TransferJoinRequest):
    return transfer_svc.join_transfer_session(session_id, pin=body.pin, token=body.token)


@router.get("/{session_id}/files")
def list_files(request: Request, session_id: str, tk: str = Query(default="")):
    return transfer_svc.list_transfer_files(
        session_id,
        token=_extract_token(request, tk),
        host_bypass=_is_loopback(request),
    )


@router.post("/{session_id}/upload")
async def upload_files(
    request: Request,
    session_id: str,
    files: list[UploadFile] = File(...),
    tk: str = Query(default=""),
):
    if not files:
        raise HTTPException(status_code=400, detail="No files provided")
    is_host = _is_loopback(request)
    token = _extract_token(request, tk)
    saved = []
    for up in files[:25]:
        def _iter_chunks(fobj=up.file):
            while True:
                chunk = fobj.read(1024 * 1024)
                if not chunk:
                    break
                yield chunk

        entry = transfer_svc.register_uploaded_file(
            session_id=session_id,
            original_name=up.filename or "transfer_file.bin",
            chunks_iter=_iter_chunks(),
            source="host" if is_host and not token else "peer",
            token=token,
            host_bypass=is_host and not token,
        )
        saved.append(entry)
    return {"uploaded": saved}


@router.get("/{session_id}/download/{file_id}")
def download_file(request: Request, session_id: str, file_id: str, tk: str = Query(default="")):
    name, path = transfer_svc.resolve_download_file(
        session_id,
        file_id,
        token=_extract_token(request, tk),
        host_bypass=_is_loopback(request),
    )
    resp = FileResponse(path, filename=name, media_type="application/octet-stream")
    resp.headers["X-Content-Type-Options"] = "nosniff"
    return resp


@router.post("/{session_id}/stop")
def stop_transfer(request: Request, session_id: str):
    if not _is_loopback(request):
        raise HTTPException(status_code=403, detail="Only the host device can stop a transfer session")
    return transfer_svc.stop_transfer_session(session_id)
