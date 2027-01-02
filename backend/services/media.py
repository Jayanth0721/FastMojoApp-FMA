"""Media storage, metadata inspection, and HTTP range-streaming service."""

import html
import mimetypes
import os
import re
import shutil
import subprocess
import uuid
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
    find_bundled_binary,
    hidden_subprocess_kwargs,
    safe_filename,
    safe_resolve,
)
from backend.services.security import MAX_MEDIA_UPLOAD_BYTES, UPLOAD_CHUNK_BYTES

# Register common media MIME types missing on minimal Windows registries
mimetypes.add_type("video/x-matroska", ".mkv")
mimetypes.add_type("video/webm", ".webm")
mimetypes.add_type("audio/flac", ".flac")
mimetypes.add_type("audio/mp4", ".m4a")
mimetypes.add_type("audio/mp4", ".mp4a")
mimetypes.add_type("audio/ac3", ".ac3")
mimetypes.add_type("audio/eac3", ".eac3")
mimetypes.add_type("audio/opus", ".opus")
mimetypes.add_type("image/webp", ".webp")


@lru_cache(maxsize=1)
def has_ffprobe() -> bool:
    """Return whether ffprobe is bundled or available on PATH (no cold subprocess)."""
    return find_bundled_binary("ffprobe") is not None


@lru_cache(maxsize=1)
def has_pillow() -> bool:
    """Return whether Pillow (PIL) is importable."""
    try:
        import PIL.Image  # noqa: F401

        return True
    except ImportError:
        return False


@lru_cache(maxsize=256)
def _probe_duration_cached(path_str: str, size: int, mtime_ns: int) -> float | None:
    ffprobe_bin = find_bundled_binary("ffprobe")
    if not ffprobe_bin:
        return None
    try:
        probe = subprocess.run(
            [
                ffprobe_bin,
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
                path_str,
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
            **hidden_subprocess_kwargs(),
        )
        output = probe.stdout.strip()
        if output:
            return float(output)
    except Exception:
        return None
    return None


def _probe_duration(file_path: Path) -> float | None:
    if not has_ffprobe():
        return None
    try:
        st = file_path.stat()
    except OSError:
        return None
    return _probe_duration_cached(str(file_path), st.st_size, st.st_mtime_ns)


@lru_cache(maxsize=256)
def _probe_video_meta_cached(path_str: str, size: int, mtime_ns: int) -> dict[str, Any]:
    ffprobe_bin = find_bundled_binary("ffprobe")
    if not ffprobe_bin:
        return {}
    try:
        import json

        probe = subprocess.run(
            [
                ffprobe_bin,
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
                path_str,
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
            **hidden_subprocess_kwargs(),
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


def _probe_video_meta(file_path: Path) -> dict[str, Any]:
    """Extract width, height, codec, and duration using ffprobe (cached by size/mtime)."""
    if not has_ffprobe():
        return {}
    try:
        st = file_path.stat()
    except OSError:
        return {}
    return dict(_probe_video_meta_cached(str(file_path), st.st_size, st.st_mtime_ns))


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
    """Stream uploaded media files safely into ``UPLOAD_DIR`` without buffering in memory."""
    results: list[dict[str, str]] = []
    for upload in files:
        if not upload.filename:
            continue
        clean_name = safe_filename(upload.filename)
        dest_path = safe_resolve(UPLOAD_DIR, clean_name)
        tmp_path = dest_path.parent / f".upload.{os.getpid()}.{uuid.uuid4().hex[:12]}.tmp"
        total = 0
        try:
            with tmp_path.open("wb") as out:
                while True:
                    chunk = await upload.read(UPLOAD_CHUNK_BYTES)
                    if not chunk:
                        break
                    total += len(chunk)
                    if total > MAX_MEDIA_UPLOAD_BYTES:
                        raise HTTPException(
                            status_code=413,
                            detail="Media upload exceeds size limit",
                        )
                    out.write(chunk)
            os.replace(tmp_path, dest_path)
        except Exception:
            try:
                tmp_path.unlink(missing_ok=True)
            except OSError:
                pass
            raise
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


def _probe_audio_tracks_for_path(file_path: Path) -> list[dict[str, Any]]:
    """Return audio stream metadata (index, language, title, codec, channels) via ffprobe."""
    ffprobe_bin = find_bundled_binary("ffprobe")
    if not ffprobe_bin:
        return []
    try:
        import json

        probe = subprocess.run(
            [
                ffprobe_bin,
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=index,codec_name,channels,bit_rate:stream_tags=language,title",
                "-of",
                "json",
                str(file_path),
            ],
            capture_output=True,
            text=True,
            timeout=8,
            check=False,
            **hidden_subprocess_kwargs(),
        )
        data = json.loads(probe.stdout or "{}")
        tracks: list[dict[str, Any]] = []
        for audio_idx, st in enumerate(data.get("streams") or []):
            tags = st.get("tags") or {}
            lang = str(tags.get("language") or tags.get("LANGUAGE") or "").strip()
            title = str(tags.get("title") or tags.get("TITLE") or "").strip()
            codec = str(st.get("codec_name") or "").upper()
            channels = int(st.get("channels") or 0)
            br_raw = st.get("bit_rate") or tags.get("BPS") or tags.get("BPS-eng")
            try:
                bit_rate = int(br_raw) if br_raw else None
            except (TypeError, ValueError):
                bit_rate = None
            tracks.append({
                "audio_index": audio_idx,
                "stream_index": int(st.get("index") or audio_idx),
                "language": lang or "und",
                "title": title,
                "codec": codec,
                "channels": channels,
                "bit_rate": bit_rate,
            })
        return tracks
    except Exception:
        return []


SUBTITLE_SIDECAR_EXTENSIONS = (".srt", ".vtt", ".ass", ".ssa", ".smi", ".sami", ".lrc")

_SUB_LANG_ALIASES = {
    "en": "en", "eng": "en", "english": "en",
    "hi": "hi", "hin": "hi", "hindi": "hi",
    "te": "te", "tel": "te", "telugu": "te",
    "ta": "ta", "tam": "ta", "tamil": "ta",
    "ml": "ml", "mal": "ml", "malayalam": "ml",
    "kn": "kn", "kan": "kn", "kannada": "kn",
    "mr": "mr", "mar": "mr", "marathi": "mr",
    "gu": "gu", "guj": "gu", "gujarati": "gu",
    "pa": "pa", "pan": "pa", "punjabi": "pa",
    "bn": "bn", "ben": "bn", "bengali": "bn",
    "ur": "ur", "urd": "ur", "urdu": "ur",
    "or": "or", "ori": "or", "odia": "or",
    "as": "as", "asm": "as", "assamese": "as",
    "ne": "ne", "nep": "ne", "nepali": "ne",
    "si": "si", "sin": "si", "sinhala": "si",
    "es": "es", "spa": "es", "spanish": "es",
    "fr": "fr", "fre": "fr", "fra": "fr", "french": "fr",
    "de": "de", "ger": "de", "deu": "de", "german": "de",
    "it": "it", "ita": "it", "italian": "it",
    "pt": "pt", "por": "pt", "portuguese": "pt",
    "nl": "nl", "dut": "nl", "nld": "nl", "dutch": "nl",
    "pl": "pl", "pol": "pl", "polish": "pl",
    "ru": "ru", "rus": "ru", "russian": "ru",
    "tr": "tr", "tur": "tr", "turkish": "tr",
    "ar": "ar", "ara": "ar", "arabic": "ar",
    "fa": "fa", "per": "fa", "fas": "fa", "persian": "fa",
    "id": "id", "ind": "id", "indonesian": "id",
    "vi": "vi", "vie": "vi", "vietnamese": "vi",
    "th": "th", "tha": "th", "thai": "th",
    "ja": "ja", "jpn": "ja", "japanese": "ja",
    "ko": "ko", "kor": "ko", "korean": "ko",
    "zh": "zh", "chi": "zh", "zho": "zh", "chinese": "zh",
    "und": "und",
}

_SIDECAR_BOUNDARY_CHARS = " ._-(["
_SUBTITLE_TIME_RE = re.compile(r"(?<!\d)(?:(\d{1,2}):)?(\d{1,2}:\d{2})[,.](\d{3})(?!\d)")
_VTT_TIMESTAMP_MS_RE = re.compile(r"^(\d+):(\d{2}):(\d{2})[.:](\d{1,3})$")
_LRC_TAG_RE = re.compile(r"\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]")


def _sidecar_subtitle_files(file_path: Path) -> list[Path]:
    """Return sidecar subtitle files in the same folder whose names match the media filename."""
    stem = file_path.stem.strip().lower()
    if not stem:
        return []
    try:
        entries = list(file_path.parent.iterdir())
    except OSError:
        return []
    media_resolved: Path | None = None
    matches: list[Path] = []
    for entry in entries:
        try:
            if entry.name.startswith(".") or not entry.is_file() or entry.is_symlink():
                continue
        except OSError:
            continue
        if entry.suffix.lower() not in SUBTITLE_SIDECAR_EXTENSIONS:
            continue
        try:
            if media_resolved is None:
                media_resolved = file_path.resolve()
            if entry.resolve() == media_resolved:
                continue
        except OSError:
            pass
        sub_stem = entry.stem.strip().lower()
        if not sub_stem:
            continue
        if sub_stem == stem:
            matches.append(entry)
            continue
        # Match `<movie>.<lang>.srt` and also shorter `<movie>.srt` for release-style names.
        if sub_stem.startswith(stem) and sub_stem[len(stem)] in _SIDECAR_BOUNDARY_CHARS:
            matches.append(entry)
            continue
        if stem.startswith(sub_stem) and stem[len(sub_stem)] in _SIDECAR_BOUNDARY_CHARS:
            matches.append(entry)
    matches.sort(key=lambda p: (p.name.lower(), p.name))
    return matches


def _infer_sidecar_language(file_path: Path, sub_path: Path) -> tuple[str, str]:
    """Infer a short language label from a sidecar suffix like `Movie.en.srt`."""
    stem = file_path.stem.strip().lower()
    sub_stem = sub_path.stem.strip().lower()
    remainder = sub_stem[len(stem):] if sub_stem.startswith(stem) else ""
    tokens = [t for t in re.split(r"[ ._\-()\[\]]+", remainder) if t]
    lang = "und"
    for tok in tokens:
        mapped = _SUB_LANG_ALIASES.get(tok)
        if mapped:
            lang = mapped
            break
        if tok in {"forced", "sdh", "cc", "default", "full", "sub", "subs", "subtitle", "subtitles"}:
            continue
        if tok.isalpha() and 2 <= len(tok) <= 3:
            lang = tok
            break
    return lang, sub_path.name


def _decode_subtitle_bytes(raw: bytes) -> str:
    if raw.startswith((b"\xff\xfe", b"\xfe\xff")):
        try:
            return raw.decode("utf-16")
        except UnicodeDecodeError:
            pass
    for encoding in ("utf-8-sig", "utf-8", "cp1252", "latin-1"):
        try:
            return raw.decode(encoding)
        except UnicodeDecodeError:
            continue
    return raw.decode("utf-8", errors="replace")


def _fmt_vtt_ms(ms: int) -> str:
    ms = max(0, int(ms))
    hours = ms // 3_600_000
    minutes = (ms % 3_600_000) // 60_000
    seconds = (ms % 60_000) // 1000
    millis = ms % 1000
    return f"{hours:02d}:{minutes:02d}:{seconds:02d}.{millis:03d}"


def _srt_to_webvtt(raw: str) -> str:
    def _normalize_ts(match: re.Match[str]) -> str:
        hours = int(match.group(1)) if match.group(1) else 0
        return f"{hours:02d}:{match.group(2)}.{match.group(3)}"

    lines: list[str] = []
    for line in raw.lstrip("\ufeff").split("\n"):
        if "-->" in line:
            line = _SUBTITLE_TIME_RE.sub(_normalize_ts, line)
        lines.append(line)
    body = "\n".join(lines).strip()
    return "WEBVTT\n\n" + body + "\n"


def _ass_time_to_vtt(value: str) -> str | None:
    m = _VTT_TIMESTAMP_MS_RE.match(value.strip())
    if not m:
        return None
    hours = int(m.group(1))
    millis = m.group(4).ljust(3, "0")[:3]
    return f"{hours:02d}:{m.group(2)}:{m.group(3)}.{millis}"


def _ass_to_webvtt(raw: str) -> str:
    start_idx, end_idx, text_idx, num_fields = 1, 2, 9, 10
    cues: list[str] = []
    for line in raw.split("\n"):
        stripped = line.strip()
        if stripped.lower().startswith("format:"):
            cols = [c.strip().lower() for c in stripped.split(":", 1)[1].split(",")]
            if "start" in cols and "end" in cols and "text" in cols:
                start_idx = cols.index("start")
                end_idx = cols.index("end")
                text_idx = cols.index("text")
                num_fields = len(cols)
        elif stripped.lower().startswith("dialogue:"):
            parts = stripped.split(":", 1)[1].split(",", max(0, num_fields - 1))
            if len(parts) <= max(start_idx, end_idx, text_idx):
                continue
            start_t = _ass_time_to_vtt(parts[start_idx])
            end_t = _ass_time_to_vtt(parts[end_idx])
            text = re.sub(r"\{[^}]*\}", "", parts[text_idx])
            text = text.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ").strip()
            if start_t and end_t and text:
                cues.append(f"{start_t} --> {end_t}\n{text}")
    return "WEBVTT\n\n" + ("\n\n".join(cues) + "\n" if cues else "")


def _smi_to_webvtt(raw: str) -> str:
    syncs: list[tuple[int, str]] = []
    pattern = re.compile(r"<sync\s+start\s*=\s*(\d+)[^>]*>([\s\S]*?)(?=<sync\s+start\s*=|</body>|$)", re.IGNORECASE)
    for m in pattern.finditer(raw):
        text = re.sub(r"<br\s*/?>", "\n", m.group(2), flags=re.IGNORECASE)
        text = re.sub(r"<[^>]+>", "", text)
        text = html.unescape(text).strip()
        syncs.append((int(m.group(1)), text))
    cues: list[str] = []
    for i, (ms, text) in enumerate(syncs):
        if not text:
            continue
        end_ms = syncs[i + 1][0] if i + 1 < len(syncs) else ms + 4000
        if end_ms <= ms:
            end_ms = ms + 500
        cues.append(f"{_fmt_vtt_ms(ms)} --> {_fmt_vtt_ms(end_ms)}\n{text}")
    return "WEBVTT\n\n" + ("\n\n".join(cues) + "\n" if cues else "")


def _lrc_to_webvtt(raw: str) -> str:
    items: list[tuple[int, str]] = []
    for line in raw.split("\n"):
        tags = list(_LRC_TAG_RE.finditer(line))
        if not tags:
            continue
        text = re.sub(r"\[[^\]]+\]", "", line).strip()
        for m in tags:
            minutes = int(m.group(1))
            seconds = int(m.group(2))
            frac = m.group(3) or ""
            if len(frac) == 1:
                millis = int(frac) * 100
            elif len(frac) == 2:
                millis = int(frac) * 10
            elif frac:
                millis = int(frac[:3])
            else:
                millis = 0
            items.append((minutes * 60_000 + seconds * 1000 + millis, text))
    items.sort(key=lambda item: item[0])
    cues: list[str] = []
    for i, (ms, text) in enumerate(items):
        if not text:
            continue
        end_ms = items[i + 1][0] if i + 1 < len(items) else ms + 4000
        if end_ms <= ms:
            end_ms = max(ms + 500, end_ms)
        cues.append(f"{_fmt_vtt_ms(ms)} --> {_fmt_vtt_ms(end_ms)}\n{text}")
    return "WEBVTT\n\n" + ("\n\n".join(cues) + "\n" if cues else "")


def _extract_sidecar_subtitle_webvtt(sub_path: Path) -> str:
    try:
        raw_bytes = sub_path.read_bytes()
    except OSError:
        raise HTTPException(status_code=404, detail="Subtitle file not found")
    raw = _decode_subtitle_bytes(raw_bytes).replace("\r\n", "\n").replace("\r", "\n")
    ext = sub_path.suffix.lower()
    stripped = raw.lstrip("\ufeff \t\n")
    if ext == ".vtt" or stripped.upper().startswith("WEBVTT"):
        body = stripped.strip()
        if not body.upper().startswith("WEBVTT"):
            body = "WEBVTT\n\n" + body
        return body + "\n"
    if ext == ".srt":
        return _srt_to_webvtt(raw)
    if ext in (".ass", ".ssa"):
        return _ass_to_webvtt(raw)
    if ext in (".smi", ".sami"):
        return _smi_to_webvtt(raw)
    if ext == ".lrc":
        return _lrc_to_webvtt(raw)
    raise HTTPException(status_code=400, detail="Unsupported external subtitle format")


def _probe_embedded_subtitle_tracks_for_path(file_path: Path) -> list[dict[str, Any]]:
    """Return embedded subtitle stream metadata (sub_index, language, title, codec) via ffprobe."""
    ffprobe_bin = find_bundled_binary("ffprobe")
    if not ffprobe_bin:
        return []
    try:
        import json

        probe = subprocess.run(
            [
                ffprobe_bin,
                "-v",
                "error",
                "-select_streams",
                "s",
                "-show_entries",
                "stream=index,codec_name:stream_tags=language,title",
                "-of",
                "json",
                str(file_path),
            ],
            capture_output=True,
            text=True,
            timeout=8,
            check=False,
            **hidden_subprocess_kwargs(),
        )
        data = json.loads(probe.stdout or "{}")
        subs: list[dict[str, Any]] = []
        for sub_idx, st in enumerate(data.get("streams") or []):
            tags = st.get("tags") or {}
            lang = str(tags.get("language") or tags.get("LANGUAGE") or "").strip()
            title = str(tags.get("title") or tags.get("TITLE") or "").strip()
            codec = str(st.get("codec_name") or "").upper()
            subs.append({
                "sub_index": sub_idx,
                "stream_index": int(st.get("index") or sub_idx),
                "language": lang or "und",
                "title": title,
                "codec": codec,
            })
        return subs
    except Exception:
        return []


def _probe_subtitle_tracks_for_path(file_path: Path) -> list[dict[str, Any]]:
    """Return embedded + matching sidecar subtitle tracks for a media file."""
    tracks = list(_probe_embedded_subtitle_tracks_for_path(file_path))
    embedded_count = len(tracks)
    for offset, sub_path in enumerate(_sidecar_subtitle_files(file_path)):
        lang, title = _infer_sidecar_language(file_path, sub_path)
        tracks.append({
            "sub_index": embedded_count + offset,
            "stream_index": embedded_count + offset,
            "language": lang,
            "title": title,
            "codec": sub_path.suffix.lstrip(".").upper(),
        })
    return tracks


def probe_subtitle_tracks(filename: str) -> list[dict[str, Any]]:
    """Return embedded subtitle tracks for an uploaded media file."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return _probe_subtitle_tracks_for_path(file_path)


def _extract_embedded_subtitle_webvtt_for_path(file_path: Path, sub_track: int) -> str:
    """Extract an embedded text subtitle stream to WebVTT via ffmpeg."""
    ffmpeg_bin = find_bundled_binary("ffmpeg")
    if not ffmpeg_bin:
        raise HTTPException(status_code=503, detail="ffmpeg is required to extract embedded subtitles")
    proc = subprocess.run(
        [
            ffmpeg_bin,
            "-y",
            "-i",
            str(file_path),
            "-map",
            f"0:s:{sub_track}",
            "-f",
            "webvtt",
            "pipe:1",
        ],
        capture_output=True,
        timeout=45,
        check=False,
        **hidden_subprocess_kwargs(),
    )
    out = proc.stdout.decode("utf-8", errors="replace").strip()
    if proc.returncode != 0 or not out.startswith("WEBVTT"):
        raise HTTPException(
            status_code=400,
            detail="Subtitle track unavailable or image-based (PGS/VOBSUB cannot render as text)",
        )
    return out + "\n"


def _extract_subtitle_webvtt_for_path(file_path: Path, sub_track: int) -> str:
    """Extract an embedded subtitle stream or matching sidecar file as WebVTT."""
    if sub_track < 0:
        raise HTTPException(status_code=400, detail="Invalid subtitle track index")
    embedded = _probe_embedded_subtitle_tracks_for_path(file_path)
    if sub_track < len(embedded):
        return _extract_embedded_subtitle_webvtt_for_path(file_path, sub_track)
    sidecars = _sidecar_subtitle_files(file_path)
    sidecar_idx = sub_track - len(embedded)
    if sidecar_idx >= len(sidecars):
        raise HTTPException(status_code=400, detail="Subtitle track unavailable")
    return _extract_sidecar_subtitle_webvtt(sidecars[sidecar_idx])


def extract_subtitle_webvtt(filename: str, sub_track: int = 0) -> str:
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return _extract_subtitle_webvtt_for_path(file_path, sub_track)


def probe_audio_tracks(filename: str) -> list[dict[str, Any]]:
    """Return audio stream metadata for an uploaded file via ffprobe."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return _probe_audio_tracks_for_path(file_path)


def _ensure_audio_only_m4a(file_path: Path, audio_track: int) -> Path:
    """Extract only one audio stream into a cached fast-start `.m4a` (<1-3s even on 10GB MKV)."""
    if audio_track < 0:
        raise HTTPException(status_code=400, detail="Invalid audio track index")
    cache_dir = UPLOAD_DIR / ".track_cache"
    cache_dir.mkdir(parents=True, exist_ok=True)
    st = file_path.stat()
    key = hashlib.sha256(
        f"{file_path.resolve()}|{st.st_size}|{st.st_mtime_ns}|aud|ac2|{audio_track}".encode("utf-8", errors="ignore")
    ).hexdigest()[:16]
    cached = cache_dir / f"{key}.aud{audio_track}.ac2.m4a"
    if cached.exists() and cached.stat().st_size > 0:
        return cached

    ffmpeg_bin = find_bundled_binary("ffmpeg")
    if not ffmpeg_bin:
        raise HTTPException(status_code=503, detail="ffmpeg is required to switch audio tracks")

    tmp_path = cache_dir / f".{key}.aud{audio_track}.tmp.m4a"
    cmd = [
        ffmpeg_bin,
        "-y",
        "-i",
        str(file_path),
        "-vn",
        "-sn",
        "-dn",
        "-map",
        f"0:a:{audio_track}",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-b:a",
        "192k",
        "-movflags",
        "+faststart",
        str(tmp_path),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=180, check=False, **hidden_subprocess_kwargs())
    if proc.returncode != 0 or not tmp_path.exists() or tmp_path.stat().st_size == 0:
        tmp_path.unlink(missing_ok=True)
        raise HTTPException(status_code=400, detail=f"Unable to select audio track {audio_track}")
    tmp_path.replace(cached)
    return cached


def build_live_audio_stream_response(
    file_path: Path, audio_track: int = 0, start_sec: float = 0.0
) -> StreamingResponse:
    """Stream one embedded audio track immediately as MP3 chunks starting at `start_sec`."""
    if audio_track < 0:
        raise HTTPException(status_code=400, detail="Invalid audio track index")
    ffmpeg_bin = find_bundled_binary("ffmpeg")
    if not ffmpeg_bin:
        raise HTTPException(status_code=503, detail="ffmpeg is required to switch audio tracks")

    cmd = [ffmpeg_bin, "-hide_banner", "-loglevel", "error"]
    safe_start = max(0.0, float(start_sec or 0.0))
    if safe_start > 0.05:
        cmd.extend(["-ss", f"{safe_start:.3f}"])
    cmd.extend([
        "-i",
        str(file_path),
        "-vn",
        "-sn",
        "-dn",
        "-map",
        f"0:a:{audio_track}",
        "-ac",
        "2",
        "-c:a",
        "libmp3lame",
        "-b:a",
        "192k",
        "-flush_packets",
        "1",
        "-f",
        "mp3",
        "pipe:1",
    ])
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        **hidden_subprocess_kwargs(),
    )

    def _iter_audio():
        try:
            assert proc.stdout is not None
            while True:
                chunk = proc.stdout.read(16384)
                if not chunk:
                    break
                yield chunk
        finally:
            try:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=2)
            except Exception:
                pass

    return StreamingResponse(
        _iter_audio(),
        media_type="audio/mpeg",
        headers={
            "Cache-Control": "no-store",
            "X-Content-Type-Options": "nosniff",
        },
    )


def build_audio_stream_response(
    filename: str,
    request: Request,
    audio_track: int = 0,
    start_sec: float = 0.0,
    live: bool = False,
) -> StreamingResponse | FileResponse:
    """Serve an extracted single audio stream (`audio/mpeg` live or cached `audio/mp4`) cleanly."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    if live or start_sec > 0.05:
        return build_live_audio_stream_response(file_path, audio_track=audio_track, start_sec=start_sec)
    cached = _ensure_audio_only_m4a(file_path, audio_track)
    resp = _serve_file_with_ranges(cached, "audio/mp4", request)
    resp.headers["X-Content-Type-Options"] = "nosniff"
    return resp


def _ensure_audio_track_mp4(file_path: Path, audio_track: int) -> Path:
    """Remux one audio stream (AC3/EAC3/DTS/TrueHD/etc.) as fast-start MP4 with stereo AAC downmix."""
    if audio_track < 0:
        raise HTTPException(status_code=400, detail="Invalid audio track index")
    cache_dir = UPLOAD_DIR / ".track_cache"
    cache_dir.mkdir(parents=True, exist_ok=True)
    st = file_path.stat()
    key = hashlib.sha256(
        f"{file_path.resolve()}|{st.st_size}|{st.st_mtime_ns}|ac2|{audio_track}".encode("utf-8", errors="ignore")
    ).hexdigest()[:16]
    cached = cache_dir / f"{key}.a{audio_track}.ac2.mp4"
    if cached.exists() and cached.stat().st_size > 0:
        return cached

    ffmpeg_bin = find_bundled_binary("ffmpeg")
    if not ffmpeg_bin:
        raise HTTPException(status_code=503, detail="ffmpeg is required to switch audio tracks")

    tmp_path = cache_dir / f".{key}.a{audio_track}.tmp.mp4"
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
        "-ac",
        "2",
        "-b:a",
        "192k",
        "-movflags",
        "+faststart",
        str(tmp_path),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=180, check=False, **hidden_subprocess_kwargs())
    if proc.returncode != 0 or not tmp_path.exists() or tmp_path.stat().st_size == 0:
        tmp_path.unlink(missing_ok=True)
        raise HTTPException(status_code=400, detail=f"Unable to select audio track {audio_track}")
    tmp_path.replace(cached)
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


def _downmixed_track_mime(file_path: Path) -> str:
    """Return container MIME for a remuxed/downmixed track (audio-only vs video source)."""
    if file_path.suffix.lower() in AUDIO_EXTENSIONS:
        return "audio/mp4"
    return "video/mp4"


def build_media_response(
    filename: str,
    request: Request,
    audio_track: int | None = None,
    downmix: bool = False,
) -> StreamingResponse | FileResponse:
    """Serve a media file (or selected/downmixed audio track) with HTTP byte-range support."""
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")

    track_idx = audio_track if audio_track is not None else 0
    if downmix or track_idx > 0:
        cached = _ensure_audio_track_mp4(file_path, track_idx)
        return _serve_file_with_ranges(cached, _downmixed_track_mime(file_path), request)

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

    ffmpeg_bin = find_bundled_binary("ffmpeg") or "ffmpeg"
    cmd_copy = [
        ffmpeg_bin,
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
    proc = subprocess.run(cmd_copy, capture_output=True, text=True, timeout=180, check=False, **hidden_subprocess_kwargs())
    mode = "lossless-copy"
    if proc.returncode != 0 or not out_path.exists() or out_path.stat().st_size == 0:
        # Clean fallback re-encode if container keyframe boundary rejects stream copy
        cmd_reenc = [
            ffmpeg_bin,
            "-y",
            "-ss",
            f"{s:.3f}",
            "-to",
            f"{e:.3f}",
            "-i",
            str(src_path),
            str(out_path),
        ]
        proc2 = subprocess.run(cmd_reenc, capture_output=True, text=True, timeout=300, check=False, **hidden_subprocess_kwargs())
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


import hashlib
import threading

_LOCAL_INDEX_LOCK = threading.Lock()
_LOCAL_FOLDER_MAP: dict[str, Path] = {}
_LOCAL_ITEM_MAP: dict[str, tuple[Path, str]] = {}
_MAX_LOCAL_SCAN_DEPTH = 4
_MAX_LOCAL_SCAN_FILES = 5000
_SKIP_SCAN_DIRS = {".git", ".venv", "node_modules", "__pycache__", ".cache", "target"}


def _local_token(prefix: str, path: Path) -> str:
    digest = hashlib.sha256(str(path.resolve()).encode("utf-8", errors="ignore")).hexdigest()[:16]
    return f"{prefix}_{digest}"


def _local_scan_roots() -> list[Path]:
    from backend.services.storage_db import get_settings

    candidates: list[Path] = []
    home = Path.home()
    for name in ("Videos", "Music", "Downloads", "Desktop", "Documents", "OneDrive"):
        p = home / name
        if p.is_dir():
            candidates.append(p)
    settings = get_settings()
    extra = settings.get("local_media_roots") or []
    if isinstance(extra, list):
        for raw in extra:
            if isinstance(raw, str) and raw.strip():
                p = Path(raw.strip())
                if p.is_dir():
                    candidates.append(p)
    deduped: list[Path] = []
    seen: set[Path] = set()
    for c in candidates:
        try:
            r = c.resolve()
        except OSError:
            continue
        if r not in seen:
            seen.add(r)
            deduped.append(r)
    return deduped


def _scan_dir_for_media(
    root: Path,
    folder_acc: dict[str, dict[str, Any]],
    folder_paths: dict[str, Path],
    file_counter: list[int],
) -> None:
    stack: list[tuple[Path, int]] = [(root, 0)]
    while stack and file_counter[0] < _MAX_LOCAL_SCAN_FILES:
        current, depth = stack.pop()
        try:
            entries = list(current.iterdir())
        except OSError:
            continue
        for entry in entries:
            if file_counter[0] >= _MAX_LOCAL_SCAN_FILES:
                break
            name = entry.name
            if name.startswith(".") or name in _SKIP_SCAN_DIRS:
                continue
            try:
                if entry.is_symlink():
                    continue
                if entry.is_dir():
                    if depth < _MAX_LOCAL_SCAN_DEPTH:
                        stack.append((entry, depth + 1))
                    continue
                if not entry.is_file():
                    continue
                ext = entry.suffix.lower()
                if ext in VIDEO_EXTENSIONS or ext in {".ts", ".mts", ".m2ts", ".3gp"}:
                    kind = "video"
                elif ext in AUDIO_EXTENSIONS or ext in {".opus", ".aiff", ".amr"}:
                    kind = "audio"
                else:
                    continue
                size = entry.stat().st_size
            except OSError:
                continue
            file_counter[0] += 1
            fid = _local_token("d", current)
            folder_paths[fid] = current
            slot = folder_acc.get(fid)
            if slot is None:
                folder_acc[fid] = {
                    "id": fid,
                    "name": current.name or str(current),
                    "count": 1,
                    "total_size": size,
                    "kind": kind,
                }
            else:
                slot["count"] += 1
                slot["total_size"] += size
                if kind == "video":
                    slot["kind"] = "video"


def list_local_media_folders() -> dict[str, Any]:
    """Scan local media roots (~/Videos, ~/Music, and user-added folders) with opaque IDs."""
    folder_acc: dict[str, dict[str, Any]] = {}
    folder_paths: dict[str, Path] = {}
    counter = [0]
    for root in _local_scan_roots():
        _scan_dir_for_media(root, folder_acc, folder_paths, counter)
    with _LOCAL_INDEX_LOCK:
        _LOCAL_FOLDER_MAP.clear()
        _LOCAL_FOLDER_MAP.update(folder_paths)
    folders = sorted(folder_acc.values(), key=lambda f: f["name"].lower())
    return {
        "supported": True,
        "permission_required": False,
        "folders": folders,
    }


def list_local_media_folder_items(folder_id: str) -> dict[str, Any]:
    """Return playable video/audio items inside one previously scanned local folder."""
    if not re.match(r"^d_[0-9a-f]{16}$", folder_id):
        raise HTTPException(status_code=400, detail="Invalid folder id")
    with _LOCAL_INDEX_LOCK:
        folder_path = _LOCAL_FOLDER_MAP.get(folder_id)
    if folder_path is None or not folder_path.is_dir():
        raise HTTPException(status_code=404, detail="Folder not found")

    items: list[dict[str, Any]] = []
    new_map: dict[str, tuple[Path, str]] = {}
    try:
        entries = sorted(folder_path.iterdir(), key=lambda p: p.name.lower())
    except OSError:
        entries = []
    for entry in entries:
        if entry.name.startswith(".") or not entry.is_file() or entry.is_symlink():
            continue
        ext = entry.suffix.lower()
        if ext in VIDEO_EXTENSIONS or ext in {".ts", ".mts", ".m2ts", ".3gp"}:
            category = "video"
        elif ext in AUDIO_EXTENSIONS or ext in {".opus", ".aiff", ".amr"}:
            category = "audio"
        else:
            continue
        try:
            st = entry.stat()
        except OSError:
            continue
        mime, _ = mimetypes.guess_type(str(entry))
        mime = mime or ("video/mp4" if category == "video" else "audio/mpeg")
        item_id = _local_token("f", entry)
        new_map[item_id] = (entry, mime)
        items.append({
            "id": item_id,
            "name": entry.name,
            "size": st.st_size,
            "category": category,
            "mime": mime,
            "modified": st.st_mtime,
            "favorite": False,
            "url": f"/api/media/local-stream/{item_id}",
        })
    with _LOCAL_INDEX_LOCK:
        if len(_LOCAL_ITEM_MAP) > 10000:
            _LOCAL_ITEM_MAP.clear()
        _LOCAL_ITEM_MAP.update(new_map)
    return {
        "folder_id": folder_id,
        "folder_name": folder_path.name or str(folder_path),
        "favorite_supported": False,
        "items": items,
    }


def set_local_media_favorite(item_id: str, favorite: bool) -> dict[str, Any]:
    """Desktop parity stub: local favourites stay in browser localStorage."""
    if not re.match(r"^(?:[vai]_\d+|f_[0-9a-f]{16})$", item_id or ""):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    return {
        "ok": True,
        "favorite": bool(favorite),
        "supported": False,
        "confirmation_required": False,
    }


def list_system_trash_media() -> dict[str, Any]:
    """Device system Trash is Android-only; desktop returns an empty list."""
    return {"supported": False, "items": []}


def system_trash_action(action: str, item_ids: list[str]) -> dict[str, Any]:
    """Desktop parity stub for Android MediaStore trash confirmation actions."""
    if action not in ("restore", "trash"):
        raise HTTPException(status_code=400, detail="Unknown trash action")
    valid = [i for i in item_ids if isinstance(i, str) and re.match(r"^[vai]_\d+$", i.strip())]
    if not valid:
        raise HTTPException(status_code=400, detail="No valid media items")
    return {
        "ok": False,
        "supported": False,
        "confirmation_required": False,
        "error": "Device Trash is only available on Android",
    }


def add_local_media_root(raw_path: str) -> dict[str, Any]:
    """Persist a user-chosen local folder for Play Local scanning."""
    from backend.services.storage_db import get_settings, update_settings

    target = Path((raw_path or "").strip())
    if not raw_path.strip() or not target.is_dir():
        raise HTTPException(status_code=400, detail="Selected folder does not exist")
    resolved = str(target.resolve())
    settings = get_settings()
    roots = list(settings.get("local_media_roots") or [])
    if resolved not in roots:
        roots.append(resolved)
        update_settings({"local_media_roots": roots})
    return list_local_media_folders()


def _classify_local_media_category(path: Path) -> str | None:
    ext = path.suffix.lower()
    if ext in VIDEO_EXTENSIONS:
        return "video"
    if ext in AUDIO_EXTENSIONS:
        return "audio"
    if ext in IMAGE_EXTENSIONS:
        return "image"
    return None


def register_direct_local_file(raw_path: str) -> dict[str, Any] | None:
    """Index one explicit local file path passed via OS launch arguments (Open With)."""
    candidate = Path((raw_path or "").strip().strip('"'))
    if not candidate.is_file():
        return None
    category = _classify_local_media_category(candidate)
    if category is None:
        return None
    resolved = candidate.resolve()
    st = resolved.stat()
    mime, _ = mimetypes.guess_type(str(resolved))
    default_mime = (
        "video/mp4"
        if category == "video"
        else ("audio/mpeg" if category == "audio" else "image/jpeg")
    )
    mime = mime or default_mime
    item_id = _local_token("f", resolved)
    with _LOCAL_INDEX_LOCK:
        _LOCAL_ITEM_MAP[item_id] = (resolved, mime)
    return {
        "id": item_id,
        "name": resolved.name,
        "size": st.st_size,
        "category": category,
        "mime": mime,
        "modified": st.st_mtime,
        "favorite": False,
        "url": f"/api/media/local-stream/{item_id}",
    }


def get_local_media_item(item_id: str) -> dict[str, Any]:
    """Return metadata for one previously indexed local media item (no raw path)."""
    if not re.match(r"^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    st = file_path.stat()
    category = _classify_local_media_category(file_path) or "video"
    return {
        "id": item_id,
        "name": file_path.name,
        "size": st.st_size,
        "category": category,
        "mime": media_type,
        "modified": st.st_mtime,
        "favorite": False,
        "url": f"/api/media/local-stream/{item_id}",
    }


def probe_local_audio_tracks(item_id: str) -> list[dict[str, Any]]:
    """Probe embedded audio tracks for one indexed local media item via ffprobe."""
    if not re.match(r"^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, _media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return _probe_audio_tracks_for_path(file_path)


def probe_local_subtitle_tracks(item_id: str) -> list[dict[str, Any]]:
    """Probe embedded subtitle tracks for one indexed local media item via ffprobe."""
    if not re.match(r"^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, _media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return _probe_subtitle_tracks_for_path(file_path)


def extract_local_subtitle_webvtt(item_id: str, sub_track: int = 0) -> str:
    """Extract embedded subtitle stream as WebVTT for one indexed local media item."""
    if not re.match(r"^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, _media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return _extract_subtitle_webvtt_for_path(file_path, sub_track)


def stream_local_audio_only(
    item_id: str,
    request: Request,
    audio_track: int = 0,
    start_sec: float = 0.0,
    live: bool = False,
) -> StreamingResponse | FileResponse:
    """Extract and stream one embedded audio track from a local media item (live MP3 or cached `.m4a`)."""
    if not re.match(r"^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, _media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    if live or start_sec > 0.05:
        return build_live_audio_stream_response(file_path, audio_track=audio_track, start_sec=start_sec)
    cached = _ensure_audio_only_m4a(file_path, audio_track)
    resp = _serve_file_with_ranges(cached, "audio/mp4", request)
    resp.headers["X-Content-Type-Options"] = "nosniff"
    return resp


def stream_local_media_item(
    item_id: str,
    request: Request,
    audio_track: int | None = None,
    downmix: bool = False,
) -> StreamingResponse | FileResponse:
    """Stream one indexed local media item (or selected/downmixed audio track) with HTTP ranges."""
    if not re.match(r"^f_[0-9a-f]{16}$", item_id):
        raise HTTPException(status_code=400, detail="Invalid media item id")
    with _LOCAL_INDEX_LOCK:
        entry = _LOCAL_ITEM_MAP.get(item_id)
    if entry is None:
        raise HTTPException(status_code=404, detail="Local media item not indexed")
    file_path, media_type = entry
    if not file_path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    track_idx = audio_track if audio_track is not None else 0
    if downmix or track_idx > 0:
        cached = _ensure_audio_track_mp4(file_path, track_idx)
        resp = _serve_file_with_ranges(cached, _downmixed_track_mime(file_path), request)
    else:
        resp = _serve_file_with_ranges(file_path, media_type, request)
    resp.headers["X-Content-Type-Options"] = "nosniff"
    return resp
