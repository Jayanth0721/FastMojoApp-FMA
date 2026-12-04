"""Media storage, metadata inspection, and HTTP range-streaming service."""

import mimetypes
import re
import shutil
import subprocess
from functools import lru_cache
from pathlib import Path
from typing import Any, Iterator

from fastapi import HTTPException, Request, UploadFile
from fastapi.responses import FileResponse, StreamingResponse

from backend.config import (
    AUDIO_EXTENSIONS,
    CONVERT_DIR,
    IMAGE_EXTENSIONS,
    UPLOAD_DIR,
    VIDEO_EXTENSIONS,
    safe_filename,
    safe_resolve,
)

# Register common media MIME types missing on minimal Windows registries
mimetypes.add_type("video/x-matroska", ".mkv")
mimetypes.add_type("video/webm", ".webm")
mimetypes.add_type("audio/flac", ".flac")
mimetypes.add_type("audio/mp4", ".m4a")
mimetypes.add_type("audio/mp4", ".mp4a")
mimetypes.add_type("image/webp", ".webp")


@lru_cache(maxsize=1)
def has_ffprobe() -> bool:
    """Return whether ffprobe is available on PATH."""
    try:
        subprocess.run(
            ["ffprobe", "-version"],
            capture_output=True,
            timeout=3,
            check=False,
        )
        return True
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        return False


@lru_cache(maxsize=1)
def has_pillow() -> bool:
    """Return whether Pillow (PIL) is importable."""
    try:
        import PIL.Image  # noqa: F401

        return True
    except ImportError:
        return False


def _probe_duration(file_path: Path) -> float | None:
    if not has_ffprobe():
        return None
    try:
        probe = subprocess.run(
            [
                "ffprobe",
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
                str(file_path),
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        output = probe.stdout.strip()
        if output:
            return float(output)
    except Exception:
        return None
    return None


def _probe_video_meta(file_path: Path) -> dict[str, Any]:
    """Extract width, height, codec, and duration using ffprobe."""
    if not has_ffprobe():
        return {}
    try:
        import json

        probe = subprocess.run(
            [
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height,codec_name,duration",
                "-show_entries",
                "format=duration",
                "-of",
                "json",
                str(file_path),
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        data = json.loads(probe.stdout)
        meta: dict[str, Any] = {}
        # Try format duration first, then stream duration
        if "format" in data and "duration" in data["format"]:
            try:
                meta["duration"] = float(data["format"]["duration"])
            except (ValueError, TypeError):
                pass
        if "streams" in data and len(data["streams"]) > 0:
            st = data["streams"][0]
            if "width" in st and "height" in st and st["width"] and st["height"]:
                meta["width"] = int(st["width"])
                meta["height"] = int(st["height"])
            if "codec_name" in st and st["codec_name"]:
                meta["codec"] = str(st["codec_name"]).upper()
            if "duration" not in meta and "duration" in st:
                try:
                    meta["duration"] = float(st["duration"])
                except (ValueError, TypeError):
                    pass
        return meta
    except Exception:
        return {}


_PIL_MODE_BITS: dict[str, int] = {
    "1": 1,
    "L": 8,
    "P": 8,
    "RGB": 24,
    "RGBA": 32,
    "CMYK": 32,
    "YCbCr": 24,
    "LAB": 24,
    "HSV": 24,
    "I": 32,
    "F": 32,
    "LA": 16,
    "PA": 16,
    "I;16": 16,
    "I;16B": 16,
    "I;16L": 16,
    "RGBX": 32,
}


def _probe_image_meta(file_path: Path) -> dict[str, Any]:
    """Extract dimensions, DPI, and bit depth from an image with Pillow."""
    if not has_pillow():
        return {}
    try:
        from PIL import Image

        with Image.open(file_path) as img:
            meta: dict[str, Any] = {
                "width": img.size[0],
                "height": img.size[1],
            }
            dpi_info = img.info.get("dpi")
            if isinstance(dpi_info, (tuple, list)) and len(dpi_info) >= 1:
                try:
                    dpi_val = int(round(float(dpi_info[0])))
                    if dpi_val > 0:
                        meta["dpi"] = dpi_val
                except (TypeError, ValueError):
                    pass
            bit_depth = _PIL_MODE_BITS.get(img.mode)
            if bit_depth is not None:
                meta["bit_depth"] = bit_depth
            return meta
    except Exception:
        return {}


def list_media_files() -> dict[str, list[dict[str, Any]]]:
    """Scan ``UPLOAD_DIR`` and return categorized media metadata."""
    result: dict[str, list[dict[str, Any]]] = {"video": [], "audio": [], "image": []}
    if not UPLOAD_DIR.exists():
        return result

    entries = sorted(
        (p for p in UPLOAD_DIR.iterdir() if p.is_file() and not p.name.startswith(".")),
        key=lambda p: p.name.lower(),
    )
    for file_path in entries:
        ext = file_path.suffix.lower()
        stat = file_path.stat()
        info: dict[str, Any] = {
            "name": file_path.name,
            "size": stat.st_size,
            "modified": stat.st_mtime,
            "path": str(file_path.resolve()),
        }
        if ext in VIDEO_EXTENSIONS:
            v_meta = _probe_video_meta(file_path)
            if "duration" in v_meta:
                info["duration"] = v_meta["duration"]
            if "width" in v_meta and "height" in v_meta:
                info["width"] = v_meta["width"]
                info["height"] = v_meta["height"]
            if "codec" in v_meta:
                info["codec"] = v_meta["codec"]
            result["video"].append(info)
        elif ext in AUDIO_EXTENSIONS:
            duration = _probe_duration(file_path)
            if duration is not None:
                info["duration"] = duration
            result["audio"].append(info)
        elif ext in IMAGE_EXTENSIONS:
            i_meta = _probe_image_meta(file_path)
            info.update(i_meta)
            result["image"].append(info)

    return result


async def save_uploaded_media(files: list[UploadFile]) -> list[dict[str, str]]:
    """Persist uploaded media files safely into ``UPLOAD_DIR``."""
    results: list[dict[str, str]] = []
    for upload in files:
        if not upload.filename:
            continue
        clean_name = safe_filename(upload.filename)
        dest_path = safe_resolve(UPLOAD_DIR, clean_name)
        content = await upload.read()
        dest_path.write_bytes(content)
        results.append({"filename": clean_name, "url": f"/uploads/{clean_name}"})
    return results


def delete_media_file(filename: str) -> str:
    """Delete a media file from ``UPLOAD_DIR``."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    file_path.unlink()
    return clean_name


def rename_media_file(old_name: str, new_name: str) -> tuple[str, str]:
    """Rename a media file inside ``UPLOAD_DIR``."""
    clean_old = safe_filename(old_name)
    clean_new = safe_filename(new_name)
    old_path = safe_resolve(UPLOAD_DIR, clean_old)
    if not old_path.exists() or not old_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    new_path = safe_resolve(UPLOAD_DIR, clean_new)
    if new_path.exists():
        raise HTTPException(status_code=400, detail="A file with that name already exists")
    old_path.rename(new_path)
    return clean_old, clean_new


def probe_audio_tracks(filename: str) -> list[dict[str, Any]]:
    """Return audio stream metadata (index, language, title, codec, channels) via ffprobe."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    if not has_ffprobe():
        return []
    try:
        import json

        probe = subprocess.run(
            [
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=index,codec_name,channels:stream_tags=language,title",
                "-of",
                "json",
                str(file_path),
            ],
            capture_output=True,
            text=True,
            timeout=8,
            check=False,
        )
        data = json.loads(probe.stdout or "{}")
        tracks: list[dict[str, Any]] = []
        for audio_idx, st in enumerate(data.get("streams") or []):
            tags = st.get("tags") or {}
            lang = str(tags.get("language") or tags.get("LANGUAGE") or "").strip()
            title = str(tags.get("title") or tags.get("TITLE") or "").strip()
            codec = str(st.get("codec_name") or "").upper()
            channels = int(st.get("channels") or 0)
            tracks.append({
                "audio_index": audio_idx,
                "stream_index": int(st.get("index") or audio_idx),
                "language": lang or "und",
                "title": title,
                "codec": codec,
                "channels": channels,
            })
        return tracks
    except Exception:
        return []


def _ensure_audio_track_mp4(file_path: Path, audio_track: int) -> Path:
    """Remux a specific audio stream index into a cached fast-start MP4 for browser playback."""
    cache_dir = UPLOAD_DIR / ".track_cache"
    cache_dir.mkdir(parents=True, exist_ok=True)
    cached = cache_dir / f"{file_path.stem}.a{audio_track}.mp4"
    if cached.exists() and cached.stat().st_mtime >= file_path.stat().st_mtime and cached.stat().st_size > 0:
        return cached

    ffmpeg_bin = shutil.which("ffmpeg")
    if not ffmpeg_bin:
        raise HTTPException(status_code=503, detail="ffmpeg is required to switch audio tracks")

    cmd = [
        ffmpeg_bin,
        "-y",
        "-i",
        str(file_path),
        "-map",
        "0:v:0?",
        "-map",
        f"0:a:{audio_track}",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-movflags",
        "+faststart",
        str(cached),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=180, check=False)
    if proc.returncode != 0 or not cached.exists() or cached.stat().st_size == 0:
        cached.unlink(missing_ok=True)
        raise HTTPException(status_code=400, detail=f"Unable to select audio track {audio_track}")
    return cached


def _serve_file_with_ranges(
    file_path: Path, media_type: str, request: Request
) -> StreamingResponse | FileResponse:
    file_size = file_path.stat().st_size
    range_header = request.headers.get("range")
    if range_header:
        match = re.match(r"bytes=(\d+)-(\d*)", range_header)
        if match:
            start = int(match.group(1))
            end = int(match.group(2)) if match.group(2) else file_size - 1
            if start >= file_size or start > end:
                raise HTTPException(
                    status_code=416,
                    detail="Requested range not satisfiable",
                    headers={"Content-Range": f"bytes */{file_size}"},
                )
            end = min(end, file_size - 1)
            content_length = end - start + 1

            def iterfile() -> Iterator[bytes]:
                with open(file_path, "rb") as fh:
                    fh.seek(start)
                    remaining = content_length
                    while remaining > 0:
                        chunk = fh.read(min(65536, remaining))
                        if not chunk:
                            break
                        remaining -= len(chunk)
                        yield chunk

            headers = {
                "Content-Range": f"bytes {start}-{end}/{file_size}",
                "Accept-Ranges": "bytes",
                "Content-Length": str(content_length),
                "Content-Type": media_type,
            }
            return StreamingResponse(iterfile(), status_code=206, headers=headers)

    return FileResponse(
        file_path,
        media_type=media_type,
        headers={"Accept-Ranges": "bytes"},
    )


def build_media_response(
    filename: str, request: Request, audio_track: int | None = None
) -> StreamingResponse | FileResponse:
    """Serve a media file (or selected audio track) with HTTP byte-range support."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")

    if audio_track is not None and audio_track > 0:
        cached = _ensure_audio_track_mp4(file_path, audio_track)
        return _serve_file_with_ranges(cached, "video/mp4", request)

    media_type, _ = mimetypes.guess_type(str(file_path))
    media_type = media_type or "application/octet-stream"
    return _serve_file_with_ranges(file_path, media_type, request)


def trim_media_clip(
    filename: str,
    source_area: str = "uploads",
    start_sec: float = 0.0,
    end_sec: float = 10.0,
    output_name: str = "",
) -> dict[str, Any]:
    """Losslessly trim a video/audio file using ``ffmpeg -c copy`` into ``CONVERT_DIR``."""
    clean_name = safe_filename(filename)
    base_dir = CONVERT_DIR if (source_area or "").strip().lower() == "converted" else UPLOAD_DIR
    src_path = safe_resolve(base_dir, clean_name)
    if not src_path.exists() or not src_path.is_file():
        raise HTTPException(status_code=404, detail="Source media file not found")

    s = max(0.0, float(start_sec))
    e = float(end_sec)
    if e <= s:
        raise ValueError("End time must be greater than start time.")

    CONVERT_DIR.mkdir(parents=True, exist_ok=True)
    ext = src_path.suffix.lower() or ".mp4"
    default_stem = f"{src_path.stem}_clip_{int(s)}s_{int(e)}s"
    out_stem = Path(safe_filename(output_name or default_stem)).stem or default_stem
    out_filename = f"{out_stem}{ext}"
    out_path = safe_resolve(CONVERT_DIR, out_filename)

    cmd_copy = [
        "ffmpeg",
        "-y",
        "-ss",
        f"{s:.3f}",
        "-to",
        f"{e:.3f}",
        "-i",
        str(src_path),
        "-c",
        "copy",
        "-avoid_negative_ts",
        "make_zero",
        str(out_path),
    ]
    proc = subprocess.run(cmd_copy, capture_output=True, text=True, timeout=180, check=False)
    mode = "lossless-copy"
    if proc.returncode != 0 or not out_path.exists() or out_path.stat().st_size == 0:
        # Clean fallback re-encode if container keyframe boundary rejects stream copy
        cmd_reenc = [
            "ffmpeg",
            "-y",
            "-ss",
            f"{s:.3f}",
            "-to",
            f"{e:.3f}",
            "-i",
            str(src_path),
            str(out_path),
        ]
        proc2 = subprocess.run(cmd_reenc, capture_output=True, text=True, timeout=300, check=False)
        if proc2.returncode != 0 or not out_path.exists():
            err = (proc2.stderr or proc.stderr or "FFmpeg trim failed").strip()[-240:]
            raise RuntimeError(err)
        mode = "re-encoded"

    return {
        "success": True,
        "filename": out_filename,
        "mode": mode,
        "duration": round(e - s, 3),
        "size": out_path.stat().st_size,
    }
