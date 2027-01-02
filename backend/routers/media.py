"""Media library, byte-range streaming, Normal LAN Cast, and Movie Party endpoints."""

import os
from typing import Any, Optional

from fastapi import APIRouter, Body, File, Form, HTTPException, Request, Response, UploadFile
from fastapi.responses import StreamingResponse
from pydantic import BaseModel

from backend.services.media import (
    add_local_media_root,
    build_audio_stream_response,
    build_media_response,
    delete_media_file,
    extract_local_subtitle_webvtt,
    extract_subtitle_webvtt,
    get_local_media_item,
    list_local_media_folder_items,
    list_local_media_folders,
    list_media_files,
    list_system_trash_media,
    probe_audio_tracks,
    probe_local_audio_tracks,
    probe_local_subtitle_tracks,
    probe_subtitle_tracks,
    register_direct_local_file,
    rename_media_file,
    save_uploaded_media,
    set_local_media_favorite,
    stream_local_audio_only,
    stream_local_media_item,
    system_trash_action,
    trim_media_clip,
)
from backend.services.party import (
    PARTY_COOKIE_NAME,
    control_party,
    create_party,
    disable_normal_stream,
    enable_normal_stream,
    get_party_public_info,
    get_party_state,
    get_watch_stream_info,
    is_file_authorized_for_remote,
    join_party,
    require_authorized_viewer,
)
from backend.services.storage_db import get_settings, subscribe_events

router = APIRouter()


class NormalStreamRequest(BaseModel):
    filename: str


class PartyCreateRequest(BaseModel):
    filename: str
    auth_mode: str = "qr"
    position_sec: float = 0.0
    is_playing: bool = True
    duration_sec: float = 0.0
    audio_track: int = 0
    projector_mode: bool = False


class PartyJoinRequest(BaseModel):
    otp: str = ""
    qr_token: str = ""


class PartyControlRequest(BaseModel):
    host_secret: str
    action: str = "sync"
    position_sec: Optional[float] = None
    playback_rate: Optional[float] = None
    audio_track: Optional[int] = None
    duration_sec: Optional[float] = None
    projector_mode: Optional[bool] = None
    auth_mode: Optional[str] = None


def _is_remote_locked(request: Request) -> bool:
    if os.environ.get("FASTMOJO_DESKTOP_LAN_LOCK") != "1":
        return False
    if get_settings().get("lan_full_access", False):
        return False
    client_host = request.client.host if request.client else ""
    return client_host not in ("127.0.0.1", "::1", "localhost", "testclient", "")


def _require_local(request: Request) -> None:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Media library is only accessible on this device.")


@router.post("/api/media/upload")
async def upload_media(request: Request, files: list[UploadFile] = File(...)) -> dict:
    _require_local(request)
    uploaded = await save_uploaded_media(files)
    return {"files": uploaded}


@router.get("/api/media/list")
def list_media(request: Request) -> dict:
    _require_local(request)
    return list_media_files()


@router.get("/api/media/local-folders")
def api_list_local_folders(request: Request) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local folders are only accessible on this device.")
    return list_local_media_folders()


@router.post("/api/media/local-folders/request-permission")
def api_request_local_media_permission(request: Request) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local folders are only accessible on this device.")
    return {"supported": True, "requested": False}


@router.post("/api/media/local-folders/add-root")
def api_add_local_media_root(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local folders are only accessible on this device.")
    return add_local_media_root(str(payload.get("path", "")))


@router.get("/api/media/local-folders/{folder_id}")
def api_list_local_folder_items(folder_id: str, request: Request) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local folders are only accessible on this device.")
    return list_local_media_folder_items(folder_id)


@router.post("/api/media/local-favorite")
def api_set_local_favorite(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media is only accessible on this device.")
    return set_local_media_favorite(
        str(payload.get("item_id", "")),
        bool(payload.get("favorite", False)),
    )


@router.post("/api/media/local-trash")
def api_trash_local_media(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media is only accessible on this device.")
    raw_ids = payload.get("item_ids") or []
    item_ids = [str(i) for i in raw_ids] if isinstance(raw_ids, list) else []
    return system_trash_action("trash", item_ids)


@router.get("/api/media/system-trash")
def api_list_system_trash(request: Request) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media is only accessible on this device.")
    return list_system_trash_media()


@router.post("/api/media/system-trash/restore")
def api_restore_system_trash(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media is only accessible on this device.")
    return system_trash_action("restore", [str(payload.get("item_id", ""))])


@router.get("/api/media/local-item/{item_id}")
def api_get_local_media_item(item_id: str, request: Request) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media is only accessible on this device.")
    return get_local_media_item(item_id)


@router.get("/api/media/local-thumb/{item_id}")
def api_get_local_media_thumb(item_id: str, request: Request) -> Response:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media is only accessible on this device.")
    import re
    import shutil
    import subprocess
    import tempfile
    from pathlib import Path
    from fastapi.responses import FileResponse
    from backend.services.media import _LOCAL_INDEX_LOCK, _LOCAL_ITEM_MAP, _classify_local_media_category

    if not re.match(r"^(?:[iva]_)?f_[0-9a-f]{16}$|^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    lookup_id = item_id[2:] if item_id[:2] in ("i_", "v_", "a_") else item_id
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id) or _LOCAL_ITEM_MAP.get(lookup_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    category = _classify_local_media_category(file_path) or ""
    if category == "image":
        return FileResponse(file_path, media_type=media_type or "image/jpeg")
    if category == "video":
        cache_dir = Path(tempfile.gettempdir()) / "fma_thumbs"
        cache_dir.mkdir(parents=True, exist_ok=True)
        out_path = cache_dir / f"{lookup_id}.jpg"
        if out_path.is_file() and out_path.stat().st_size > 0:
            return FileResponse(out_path, media_type="image/jpeg")
        ffmpeg = shutil.which("ffmpeg")
        if ffmpeg:
            for ss in ("1", "0"):
                try:
                    subprocess.run(
                        [ffmpeg, "-y", "-ss", ss, "-i", str(file_path), "-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4", str(out_path)],
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                        timeout=6,
                    )
                except Exception:
                    continue
                if out_path.is_file() and out_path.stat().st_size > 0:
                    return FileResponse(out_path, media_type="image/jpeg")
    raise HTTPException(status_code=404, detail="Thumbnail unavailable")


@router.get("/api/media/local-tracks/{item_id}")
def api_get_local_media_tracks(item_id: str, request: Request) -> dict[str, Any]:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media tracks are only accessible on this device.")
    return {
        "item_id": item_id,
        "tracks": probe_local_audio_tracks(item_id),
        "subtitles": probe_local_subtitle_tracks(item_id),
    }


@router.get("/api/media/local-subtitles/{item_id}")
def api_get_local_media_subtitles(item_id: str, request: Request, track: int = 0) -> Response:
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media subtitles are only accessible on this device.")
    vtt = extract_local_subtitle_webvtt(item_id, track)
    return Response(content=vtt, media_type="text/vtt; charset=utf-8")


@router.get("/api/media/local-audio-stream/{item_id}")
def api_stream_local_audio_only(
    item_id: str,
    request: Request,
    track: int = 0,
    t: float = 0.0,
    live: int = 0,
):
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media audio is only accessible on this device.")
    return stream_local_audio_only(item_id, request, audio_track=track, start_sec=t, live=bool(live))


@router.get("/api/media/local-stream/{item_id}")
def api_stream_local_media_item(
    item_id: str,
    request: Request,
    audio_track: int | None = None,
    a: int | None = None,
    downmix: int = 0,
):
    if _is_remote_locked(request):
        raise HTTPException(status_code=403, detail="Local media streaming is only accessible on this device.")
    track = audio_track if audio_track is not None else a
    return stream_local_media_item(item_id, request, audio_track=track, downmix=bool(downmix))


@router.post("/api/media/open-local-file")
def api_open_local_file(request: Request, payload: dict[str, Any] = Body(...)) -> dict[str, Any]:
    """Register an arbitrary local media path so the Theatre Player can stream it by opaque ID."""
    _require_local(request)
    item = register_direct_local_file(str(payload.get("path", "")))
    if item is None:
        raise HTTPException(status_code=400, detail="Unsupported or missing local media file")
    return {"success": True, "item": item}


@router.get("/api/media/tracks/{filename}")
def get_media_tracks(filename: str, request: Request) -> dict:
    _require_local(request)
    return {
        "filename": filename,
        "tracks": probe_audio_tracks(filename),
        "subtitles": probe_subtitle_tracks(filename),
    }


@router.get("/api/media/subtitles/{filename}")
def get_media_subtitles(filename: str, request: Request, track: int = 0) -> Response:
    _require_local(request)
    vtt = extract_subtitle_webvtt(filename, track)
    return Response(content=vtt, media_type="text/vtt; charset=utf-8")


@router.get("/api/media/audio-stream/{filename}")
def serve_media_audio_only(
    filename: str,
    request: Request,
    track: int = 0,
    t: float = 0.0,
    live: int = 0,
):
    if _is_remote_locked(request):
        vtok = (
            request.cookies.get(PARTY_COOKIE_NAME)
            or request.headers.get("x-party-token")
            or request.query_params.get("ptk")
        )
        pid = request.query_params.get("party")
        if not is_file_authorized_for_remote(filename, viewer_token=vtok, party_id=pid):
            raise HTTPException(status_code=403, detail="Unauthorized stream access")
    return build_audio_stream_response(filename, request, audio_track=track, start_sec=t, live=bool(live))


@router.get("/uploads/{filename}")
def serve_media(
    filename: str,
    request: Request,
    audio_track: int | None = None,
    a: int | None = None,
    downmix: int = 0,
):
    if _is_remote_locked(request):
        vtok = (
            request.cookies.get(PARTY_COOKIE_NAME)
            or request.headers.get("x-party-token")
            or request.query_params.get("ptk")
        )
        pid = request.query_params.get("party")
        if not is_file_authorized_for_remote(filename, viewer_token=vtok, party_id=pid):
            raise HTTPException(status_code=403, detail="Unauthorized stream access")
    track = audio_track if audio_track is not None else a
    return build_media_response(filename, request, audio_track=track, downmix=bool(downmix))


@router.delete("/api/media/delete/{filename}")
def delete_media(filename: str, request: Request) -> dict:
    _require_local(request)
    removed = delete_media_file(filename)
    return {"success": True, "filename": removed}


@router.post("/api/media/rename/{old_name}")
def rename_media(old_name: str, request: Request, new_name: str = Form(...)) -> dict:
    _require_local(request)
    old_clean, new_clean = rename_media_file(old_name, new_name)
    return {"success": True, "old_name": old_clean, "new_name": new_clean}


@router.post("/api/media/trim")
def trim_media_endpoint(
    request: Request,
    filename: str = Form(...),
    source_area: str = Form("uploads"),
    start_sec: float = Form(0.0),
    end_sec: float = Form(10.0),
    output_name: str = Form(""),
) -> dict:
    _require_local(request)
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


@router.post("/api/stream/normal/enable")
def enable_normal_lan_stream(req: NormalStreamRequest, request: Request) -> dict[str, Any]:
    _require_local(request)
    return enable_normal_stream(req.filename, host_header=request.headers.get("host", ""))


@router.post("/api/stream/normal/disable")
def disable_normal_lan_stream(req: NormalStreamRequest, request: Request) -> dict[str, Any]:
    _require_local(request)
    return disable_normal_stream(req.filename)


@router.get("/api/watch/{filename}")
def watch_stream_meta(filename: str, request: Request) -> dict[str, Any]:
    return get_watch_stream_info(filename, host_header=request.headers.get("host", ""))


@router.post("/api/party/create")
def party_create(req: PartyCreateRequest, request: Request) -> dict[str, Any]:
    _require_local(request)
    return create_party(
        filename=req.filename,
        auth_mode=req.auth_mode,
        position_sec=req.position_sec,
        is_playing=req.is_playing,
        duration_sec=req.duration_sec,
        audio_track=req.audio_track,
        projector_mode=req.projector_mode,
        host_header=request.headers.get("host", ""),
    )


@router.get("/api/party/{party_id}/info")
def party_info(party_id: str, request: Request) -> dict[str, Any]:
    vtok = request.cookies.get(PARTY_COOKIE_NAME) or request.headers.get("x-party-token")
    return get_party_public_info(party_id, viewer_token=vtok)


@router.post("/api/party/{party_id}/join")
def party_join(party_id: str, req: PartyJoinRequest, request: Request, response: Response) -> dict[str, Any]:
    existing = request.cookies.get(PARTY_COOKIE_NAME) or request.headers.get("x-party-token")
    res = join_party(
        party_id,
        otp=req.otp,
        qr_token=req.qr_token,
        existing_viewer_token=existing,
    )
    response.set_cookie(
        key=PARTY_COOKIE_NAME,
        value=res["viewer_token"],
        httponly=True,
        samesite="lax",
        path="/",
    )
    return res


@router.get("/api/party/{party_id}/state")
def party_state(party_id: str, request: Request, host_secret: str = "") -> dict[str, Any]:
    vtok = request.cookies.get(PARTY_COOKIE_NAME) or request.headers.get("x-party-token")
    hsec = host_secret or request.headers.get("x-host-secret", "")
    return get_party_state(party_id, viewer_token=vtok, host_secret=hsec)


@router.post("/api/party/{party_id}/control")
def party_control(party_id: str, req: PartyControlRequest) -> dict[str, Any]:
    return control_party(
        party_id=party_id,
        host_secret=req.host_secret,
        action=req.action,
        position_sec=req.position_sec,
        playback_rate=req.playback_rate,
        audio_track=req.audio_track,
        duration_sec=req.duration_sec,
        projector_mode=req.projector_mode,
        auth_mode=req.auth_mode,
    )


@router.get("/api/party/{party_id}/events")
async def party_events(party_id: str, request: Request, host_secret: str = "") -> StreamingResponse:
    vtok = request.cookies.get(PARTY_COOKIE_NAME) or request.headers.get("x-party-token")
    hsec = host_secret or request.headers.get("x-host-secret", "")
    snapshot = get_party_state(party_id, viewer_token=vtok, host_secret=hsec)
    pid = snapshot["party_id"]
    return StreamingResponse(
        subscribe_events(event_type_filter=f"party.{pid}", initial_data=snapshot),
        media_type="text/event-stream",
        headers={"Cache-Control": "no-cache", "X-Accel-Buffering": "no"},
    )
