"""Cloud and Home Server (CasaOS, NAS, Google Drive, Dropbox) service.

WebDAV providers use real ``PROPFIND`` / ``GET`` / ``PUT`` requests with a short connect
timeout so unreachable NAS shares fail fast with a structured offline result. Non-WebDAV demo
profiles keep their local sample listings for offline development.
"""

from __future__ import annotations

import base64
import email.utils
import http.client
import json
import mimetypes
import os
import shutil
import socket
import threading
import time
import urllib.parse
import uuid
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from fastapi import HTTPException
from fastapi.responses import StreamingResponse

from backend.config import BASE_DIR, UPLOAD_DIR, VAULT_DIR

CONFIG_FILE = BASE_DIR / "cloud_configs.json"

WEBDAV_PROBE_TIMEOUT_SEC = 3.0
CLOUD_CONNECT_TIMEOUT = 5.0
CLOUD_CHUNK_IDLE_TIMEOUT = 30.0
MAX_PROPFIND_XML_BYTES = 2 * 1024 * 1024
MAX_CLOUD_IMPORT_BYTES = 2 * 1024 * 1024 * 1024  # 2 GiB cap
MAX_CLOUD_UPLOAD_BYTES = 256 * 1024 * 1024  # 256 MiB small-file queue cap
CLOUD_TRANSFER_MAX_WORKERS = 4
CLOUD_TRANSFER_ITEM_LIMIT = 200
PASSWORD_MASK = "\u2022" * 8
_READ_CHUNK = 1024 * 1024

_CONFIG_LOCK = threading.RLock()

DEFAULT_CONFIGS = [
    {
        "provider": "casaos_nas",
        "name": "CasaOS / Home NAS",
        "config_type": "webdav",
        "url": "http://192.168.1.100:8080/dav",
        "username": "casaos",
        "password": "",
        "path": "/media",
        "enabled": True,
        "last_synced": None,
    },
    {
        "provider": "google_drive",
        "name": "Google Drive",
        "config_type": "google_drive",
        "url": "https://drive.google.com",
        "username": "",
        "password": "",
        "path": "/FastMojoApp",
        "enabled": False,
        "last_synced": None,
    },
    {
        "provider": "dropbox",
        "name": "Dropbox",
        "config_type": "dropbox",
        "url": "https://api.dropboxapi.com",
        "username": "",
        "password": "",
        "path": "/FastMojoApp",
        "enabled": False,
        "last_synced": None,
    },
]


class _RemoteOfflineError(Exception):
    """Network / timeout / DNS failure talking to a remote WebDAV server."""


class _RemoteHttpError(Exception):
    """Non-success HTTP status or protocol error returned by a WebDAV server."""

    def __init__(self, status: int, message: str = "") -> None:
        self.status = int(status)
        self.message = message or f"WebDAV server returned HTTP {self.status}"
        super().__init__(self.message)


def _config_path() -> Path:
    return Path(CONFIG_FILE)


def _valid_provider_id(provider: Any) -> bool:
    if not isinstance(provider, str):
        return False
    trimmed = provider.strip()
    if not trimmed or trimmed != provider:
        return False
    return all(
        ch.isascii() and (ch.isalnum() or ch in "_-") for ch in trimmed
    )


def _redact_url_credentials(text: str) -> str:
    """Redact embedded ``user:pass@`` userinfo from URLs inside error strings."""
    out: list[str] = []
    rest = str(text)
    while True:
        idx = rest.find("://")
        if idx < 0:
            out.append(rest)
            break
        after = rest[idx + 3:]
        end = len(after)
        for i, ch in enumerate(after):
            if ch.isspace() or ch in "/?#)\"'>, ":
                end = i
                break
        authority = after[:end]
        out.append(rest[: idx + 3])
        at = authority.rfind("@")
        if at >= 0:
            out.append("***@" + authority[at + 1:])
        else:
            out.append(authority)
        rest = after[end:]
    return "".join(out)


def load_raw_configs() -> list[dict[str, Any]]:
    path = _config_path()
    with _CONFIG_LOCK:
        if not path.exists():
            return [dict(c) for c in DEFAULT_CONFIGS]
        try:
            with open(path, "r", encoding="utf-8") as f:
                data = json.load(f)
                if isinstance(data, list):
                    return [dict(c) for c in data if isinstance(c, dict)]
        except Exception:
            pass
        return [dict(c) for c in DEFAULT_CONFIGS]


def save_raw_configs(configs: list[dict[str, Any]]) -> None:
    path = _config_path()
    with _CONFIG_LOCK:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
        try:
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(configs, f, indent=2)
            os.replace(tmp, path)
        finally:
            try:
                if tmp.exists():
                    tmp.unlink()
            except OSError:
                pass


def _public_config(cfg: dict[str, Any]) -> dict[str, Any]:
    item = dict(cfg)
    raw_pw = item.pop("password", "")
    item["password_masked"] = PASSWORD_MASK if raw_pw else ""
    return item


def _find_provider_config(provider: str) -> dict[str, Any] | None:
    with _CONFIG_LOCK:
        for cfg in load_raw_configs():
            if cfg.get("provider") == provider:
                return dict(cfg)
    return None


def get_public_configs() -> list[dict[str, Any]]:
    with _CONFIG_LOCK:
        configs = load_raw_configs()
    return [_public_config(c) for c in configs]


def update_provider_config(provider: str, updates: dict[str, Any]) -> dict[str, Any]:
    with _CONFIG_LOCK:
        configs = load_raw_configs()
        target = None
        for c in configs:
            if c.get("provider") == provider:
                target = c
                break

        if target is None:
            target = {"provider": provider, "name": provider, "config_type": "custom", "enabled": True}
            configs.append(target)

        for k, v in updates.items():
            if k == "password" and (v == "" or v == PASSWORD_MASK or v == "****"):
                continue
            target[k] = v

        save_raw_configs(configs)
        return _public_config(target)


# ---------------------------------------------------------------------------
# WebDAV primitives
# ---------------------------------------------------------------------------


def _clean_remote_path(raw: Any) -> str:
    if raw is None or "\x00" in str(raw):
        raise HTTPException(status_code=400, detail="Invalid remote path")
    text = str(raw).replace("\\", "/")
    segs: list[str] = []
    for seg in text.split("/"):
        if seg in ("", "."):
            continue
        if seg == "..":
            raise HTTPException(status_code=400, detail="Invalid remote path")
        segs.append(seg)
    return "/" + "/".join(segs) if segs else "/"


def _join_webdav_url(base_url: str, remote_path: str) -> str:
    base = str(base_url or "").strip().rstrip("/")
    clean = _clean_remote_path(remote_path).strip("/")
    if not clean:
        return f"{base}/"
    encoded = "/".join(
        urllib.parse.quote(seg, safe="") for seg in clean.split("/") if seg
    )
    return f"{base}/{encoded}"


def _auth_headers(cfg: dict[str, Any]) -> dict[str, str]:
    username = str(cfg.get("username", "") or "")
    password = str(cfg.get("password", "") or "")
    if not username and not password:
        return {}
    token = base64.b64encode(f"{username}:{password}".encode("utf-8")).decode("ascii")
    return {"Authorization": f"Basic {token}"}


def _webdav_target(cfg: dict[str, Any], remote_path: str) -> tuple[type, str, int | None, str]:
    full = _join_webdav_url(str(cfg.get("url", "")), remote_path)
    parts = urllib.parse.urlsplit(full)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise _RemoteOfflineError("Invalid WebDAV URL")
    target = parts.path or "/"
    if parts.query:
        target = f"{target}?{parts.query}"
    cls = http.client.HTTPSConnection if parts.scheme == "https" else http.client.HTTPConnection
    return cls, parts.hostname, parts.port, target


def _open_webdav(
    cfg: dict[str, Any],
    method: str,
    remote_path: str,
    *,
    headers: dict[str, str] | None = None,
    body: bytes | None = None,
    connect_timeout: float = CLOUD_CONNECT_TIMEOUT,
    read_timeout: float = CLOUD_CHUNK_IDLE_TIMEOUT,
) -> tuple[http.client.HTTPConnection, http.client.HTTPResponse]:
    cls, host, port, target = _webdav_target(cfg, remote_path)
    req_headers = _auth_headers(cfg)
    if headers:
        req_headers.update(headers)
    conn: http.client.HTTPConnection | None = None
    try:
        conn = cls(host, port, timeout=connect_timeout)
        conn.connect()
        if conn.sock is not None:
            conn.sock.settimeout(read_timeout)
        conn.request(method, target, body=body, headers=req_headers)
        resp = conn.getresponse()
        return conn, resp
    except _RemoteOfflineError:
        if conn is not None:
            conn.close()
        raise
    except (OSError, http.client.HTTPException, ValueError) as exc:
        if conn is not None:
            conn.close()
        raise _RemoteOfflineError(_redact_url_credentials(str(exc) or exc.__class__.__name__)) from exc


def _propfind(cfg: dict[str, Any], remote_path: str, depth: int) -> str:
    try:
        conn, resp = _open_webdav(
            cfg,
            "PROPFIND",
            remote_path,
            headers={"Depth": str(depth)},
            body=b"",
            connect_timeout=WEBDAV_PROBE_TIMEOUT_SEC,
            read_timeout=WEBDAV_PROBE_TIMEOUT_SEC,
        )
    except _RemoteOfflineError:
        raise
    try:
        status = resp.status
        if status not in (200, 207):
            raise _RemoteHttpError(status)
        try:
            data = resp.read(MAX_PROPFIND_XML_BYTES + 1)
        except (OSError, http.client.HTTPException, socket.timeout) as exc:
            raise _RemoteOfflineError(
                _redact_url_credentials(str(exc) or "response read timed out")
            ) from exc
        if len(data) > MAX_PROPFIND_XML_BYTES:
            raise _RemoteHttpError(502, "WebDAV response exceeds 2 MiB limit")
        return data.decode("utf-8", errors="replace")
    finally:
        try:
            conn.close()
        except Exception:
            pass


def _local_xml_name(tag: str) -> str:
    if "}" in tag:
        tag = tag.rsplit("}", 1)[-1]
    if ":" in tag:
        tag = tag.rsplit(":", 1)[-1]
    return tag.lower()


def _xml_local_tag_text(element: ET.Element, local_name: str) -> str:
    for child in element.iter():
        if _local_xml_name(child.tag) == local_name:
            return (child.text or "").strip()
    return ""


def _cloud_file_type(name: str, is_dir: bool) -> str:
    if is_dir:
        return "folder"
    lower = (name or "").lower()
    if lower.endswith((".mp4", ".mkv", ".mov", ".avi", ".webm", ".m4v")):
        return "video"
    if lower.endswith((".mp3", ".flac", ".wav", ".ogg", ".m4a", ".aac")):
        return "audio"
    if lower.endswith((".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".svg")):
        return "image"
    if lower.endswith((".pdf", ".doc", ".docx", ".txt", ".md", ".csv", ".xlsx")):
        return "document"
    return "file"


def _webdav_href_clean_path(href_raw: str, base_prefix: str) -> str:
    if "://" in href_raw:
        after = href_raw.split("://", 1)[1]
        slash = after.find("/")
        path_only = after[slash:] if slash >= 0 else "/"
    else:
        path_only = href_raw
    decoded = urllib.parse.unquote(path_only)
    if base_prefix and decoded.startswith(base_prefix):
        decoded = decoded[len(base_prefix):]
    return "/" + decoded.strip("/")


def _multistatus_target_is_dir(xml_text: str, base_url: str, current_path: str) -> bool:
    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError:
        return False
    base_prefix = urllib.parse.urlsplit(str(base_url or "")).path.rstrip("/")
    for resp_el in root.iter():
        if _local_xml_name(resp_el.tag) != "response":
            continue
        href_raw = _xml_local_tag_text(resp_el, "href")
        if not href_raw:
            continue
        clean = _webdav_href_clean_path(href_raw, base_prefix)
        if clean == current_path:
            return any(_local_xml_name(el.tag) == "collection" for el in resp_el.iter())
    return False


def _parse_multistatus(xml_text: str, base_url: str, current_path: str) -> list[dict[str, Any]]:
    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError as exc:
        raise _RemoteHttpError(502, "Invalid WebDAV multistatus XML") from exc
    base_prefix = urllib.parse.urlsplit(str(base_url or "")).path.rstrip("/")
    entries: list[dict[str, Any]] = []
    for resp_el in root.iter():
        if _local_xml_name(resp_el.tag) != "response":
            continue
        href_raw = _xml_local_tag_text(resp_el, "href")
        if not href_raw:
            continue
        clean = _webdav_href_clean_path(href_raw, base_prefix)
        if clean == current_path:
            continue
        is_dir = any(_local_xml_name(el.tag) == "collection" for el in resp_el.iter())
        display = ""
        for el in resp_el.iter():
            if _local_xml_name(el.tag) == "displayname" and (el.text or "").strip():
                display = (el.text or "").strip()
                break
        name = display or (clean.rstrip("/").rsplit("/", 1)[-1] or "/")
        size_text = _xml_local_tag_text(resp_el, "getcontentlength")
        try:
            size = int(size_text) if size_text else 0
        except ValueError:
            size = 0
        modified = _xml_local_tag_text(resp_el, "getlastmodified")
        entries.append({
            "name": name,
            "path": clean,
            "is_dir": is_dir,
            "size": 0 if is_dir else size,
            "type": _cloud_file_type(name, is_dir),
            "modified": modified,
        })
    entries.sort(key=lambda e: (not e["is_dir"], e["name"].lower()))
    if current_path != "/":
        parent = current_path.rstrip("/").rsplit("/", 1)[0] or "/"
        entries.insert(0, {
            "name": "..",
            "path": parent,
            "is_dir": True,
            "size": 0,
            "type": "folder",
            "modified": "",
        })
    return entries


def _demo_browse_files(clean_path: str) -> list[dict[str, Any]]:
    """Sample media tree used only for non-WebDAV demo profiles / empty URLs."""
    if clean_path == "/":
        return [
            {"name": "Movies", "path": "/Movies", "is_dir": True, "size": 0, "type": "folder", "modified": "2026-11-20 14:30"},
            {"name": "Music", "path": "/Music", "is_dir": True, "size": 0, "type": "folder", "modified": "2026-11-22 10:15"},
            {"name": "Home_Videos", "path": "/Home_Videos", "is_dir": True, "size": 0, "type": "folder", "modified": "2026-11-25 18:00"},
            {"name": "Karthikeya.2.Telugu.1080p.mp4", "path": "/Karthikeya.2.Telugu.1080p.mp4", "is_dir": False, "size": 3290000000, "type": "video", "modified": "2026-11-27 19:40"},
        ]
    if clean_path == "/Movies":
        return [
            {"name": "..", "path": "/", "is_dir": True, "size": 0, "type": "folder", "modified": ""},
            {"name": "Dune.Part.Two.2024.1080p.WebRip.mp4", "path": "/Movies/Dune.Part.Two.2024.1080p.WebRip.mp4", "is_dir": False, "size": 2840000000, "type": "video", "modified": "2026-11-24 20:00"},
            {"name": "Oppenheimer.2023.IMAX.1080p.mkv", "path": "/Movies/Oppenheimer.2023.IMAX.1080p.mkv", "is_dir": False, "size": 3410000000, "type": "video", "modified": "2026-11-23 21:10"},
        ]
    if clean_path == "/Music":
        return [
            {"name": "..", "path": "/", "is_dir": True, "size": 0, "type": "folder", "modified": ""},
            {"name": "Flume_Hi_This_Is_Flume.flac", "path": "/Music/Flume_Hi_This_Is_Flume.flac", "is_dir": False, "size": 48200000, "type": "audio", "modified": "2026-11-22 11:00"},
            {"name": "Nightcall_Synthwave_Master.mp3", "path": "/Music/Nightcall_Synthwave_Master.mp3", "is_dir": False, "size": 11500000, "type": "audio", "modified": "2026-11-21 16:45"},
        ]
    return [{"name": "..", "path": "/", "is_dir": True, "size": 0, "type": "folder", "modified": ""}]


def _is_real_webdav(cfg: dict[str, Any] | None) -> bool:
    return bool(
        cfg
        and str(cfg.get("config_type", "")).lower() == "webdav"
        and str(cfg.get("url", "") or "").strip()
    )


def test_provider_connection(provider: str) -> dict[str, Any]:
    if not _valid_provider_id(provider):
        return {"ok": False, "message": "Invalid provider"}
    cfg = _find_provider_config(provider)
    if not cfg:
        return {"ok": False, "message": f"Provider '{provider}' not configured"}

    c_type = str(cfg.get("config_type", "")).lower()
    url = str(cfg.get("url", "") or "").strip()

    if c_type == "webdav":
        if not url:
            return {
                "ok": False,
                "message": "WebDAV URL is empty. Enter your CasaOS/NAS address (e.g. http://192.168.1.100:8080/dav).",
            }
        try:
            _propfind(cfg, "/", 0)
        except _RemoteOfflineError as exc:
            return {
                "ok": False,
                "message": f"Network check: {exc}. Check IP, port, and credentials for CasaOS / NAS.",
                "quota": "Offline / Reachability error",
            }
        except _RemoteHttpError as exc:
            return {
                "ok": False,
                "message": f"{exc}. Check URL and credentials.",
                "quota": "Offline / Reachability error",
            }
        with _CONFIG_LOCK:
            configs = load_raw_configs()
            for entry in configs:
                if entry.get("provider") == provider:
                    entry["last_synced"] = datetime.now().strftime("%Y-%m-%d %H:%M:%S")
            save_raw_configs(configs)
        return {
            "ok": True,
            "message": "Connected to CasaOS / NAS WebDAV successfully!",
            "quota": "Active (Storage Pool Online)",
        }

    if c_type == "google_drive":
        if not cfg.get("enabled"):
            return {"ok": False, "message": "Google Drive integration is currently disabled."}
        return {
            "ok": True,
            "message": "Google Drive connection profile verified.",
            "quota": "15.0 GB total (4.2 GB used)",
        }

    if c_type == "dropbox":
        if not cfg.get("enabled"):
            return {"ok": False, "message": "Dropbox integration is currently disabled."}
        return {
            "ok": True,
            "message": "Dropbox connection profile verified.",
            "quota": "2.0 GB total (340 MB used)",
        }

    return {"ok": True, "message": f"Profile '{provider}' active."}


def browse_remote_directory(provider: str, remote_path: str = "/") -> dict[str, Any]:
    if not _valid_provider_id(provider):
        raise HTTPException(status_code=400, detail="Invalid provider")
    clean_path = _clean_remote_path(remote_path)
    cfg = _find_provider_config(provider)
    if _is_real_webdav(cfg):
        assert cfg is not None
        try:
            xml = _propfind(cfg, clean_path, 1)
            files = _parse_multistatus(xml, str(cfg.get("url", "")), clean_path)
            return {"current_path": clean_path, "files": files, "error": None, "offline": False}
        except _RemoteOfflineError as exc:
            return {
                "current_path": clean_path,
                "files": [],
                "error": f"Network check: {exc}",
                "offline": True,
            }
        except _RemoteHttpError as exc:
            return {
                "current_path": clean_path,
                "files": [],
                "error": str(exc),
                "offline": False,
            }
    return {
        "current_path": clean_path,
        "files": _demo_browse_files(clean_path),
        "error": None,
        "offline": False,
    }


# ---------------------------------------------------------------------------
# Download / upload transfer helpers
# ---------------------------------------------------------------------------


def _remote_basename(remote_path: str) -> str:
    name = remote_path.rstrip("/").rsplit("/", 1)[-1]
    if not name or name in (".", "..") or "\x00" in name or "/" in name or "\\" in name:
        raise HTTPException(status_code=400, detail="Invalid filename")
    return name


def _download_remote(
    cfg: dict[str, Any],
    clean_remote: str,
    filename: str,
    dest_dir: Path,
) -> dict[str, Any]:
    """Stream one remote WebDAV file atomically into ``dest_dir/filename``."""
    try:
        dest_dir.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "message": f"Failed to prepare destination folder: {exc}",
            "offline": False,
        }
    dest_path = dest_dir / filename
    try:
        conn, resp = _open_webdav(
            cfg,
            "GET",
            clean_remote,
            connect_timeout=CLOUD_CONNECT_TIMEOUT,
            read_timeout=CLOUD_CHUNK_IDLE_TIMEOUT,
        )
    except _RemoteOfflineError as exc:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "message": f"Network check: {exc}",
            "offline": True,
        }
    tmp_path = dest_dir / f".cloud_import.{uuid.uuid4().hex}.tmp"
    try:
        status = resp.status
        if status < 200 or status >= 300:
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "message": f"Remote server returned HTTP {status}",
                "offline": False,
            }
        length_header = resp.getheader("Content-Length")
        if length_header:
            try:
                if int(length_header) > MAX_CLOUD_IMPORT_BYTES:
                    return {
                        "success": False,
                        "filename": filename,
                        "size": 0,
                        "message": "Remote file exceeds 2 GiB import limit",
                        "offline": False,
                    }
            except ValueError:
                pass
        written = 0
        try:
            fh = open(tmp_path, "wb")
        except OSError as exc:
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "message": f"Failed to create upload file: {exc}",
                "offline": False,
            }
        try:
            with fh:
                while True:
                    chunk = resp.read(1024 * 1024)
                    if not chunk:
                        break
                    written += len(chunk)
                    if written > MAX_CLOUD_IMPORT_BYTES:
                        raise _RemoteHttpError(413, "Remote file exceeds 2 GiB import limit")
                    try:
                        fh.write(chunk)
                    except OSError as exc:
                        return {
                            "success": False,
                            "filename": filename,
                            "size": 0,
                            "message": f"Disk write error: {exc}",
                            "offline": False,
                        }
                try:
                    fh.flush()
                except OSError:
                    pass
        except _RemoteHttpError as exc:
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "message": str(exc),
                "offline": False,
            }
        except (socket.timeout, TimeoutError):
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "message": "Download timed out waiting for remote server",
                "offline": True,
            }
        except (OSError, http.client.HTTPException) as exc:
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "message": f"Download interrupted: {_redact_url_credentials(str(exc))}",
                "offline": True,
            }
        try:
            os.replace(tmp_path, dest_path)
        except OSError as exc:
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "message": f"Failed to finalize imported file: {exc}",
                "offline": False,
            }
        return {
            "success": True,
            "filename": filename,
            "size": written,
            "local_path": str(dest_path),
            "remote_path": clean_remote,
            "message": f"Successfully imported '{filename}' to local media library",
            "offline": False,
        }
    finally:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        try:
            conn.close()
        except Exception:
            pass


def import_file_from_remote(provider: str, remote_path: str) -> dict[str, Any]:
    if not _valid_provider_id(provider):
        raise HTTPException(status_code=400, detail="Invalid provider")
    clean_remote = _clean_remote_path(remote_path)
    filename = _remote_basename(clean_remote)
    cfg = _find_provider_config(provider)
    if cfg is None:
        raise HTTPException(status_code=404, detail=f"Provider '{provider}' not configured")

    if _is_real_webdav(cfg):
        assert cfg is not None
        return _download_remote(cfg, clean_remote, filename, Path(UPLOAD_DIR))

    # Demo profile fallback (non-WebDAV / empty URL): preserve local placeholder import.
    dest_dir = Path(UPLOAD_DIR)
    dest_dir.mkdir(parents=True, exist_ok=True)
    dest_path = dest_dir / filename
    if not dest_path.exists():
        existing = sorted(dest_dir.glob("*.*"))
        if existing:
            shutil.copy2(existing[0], dest_path)
        else:
            with open(dest_path, "wb") as f:
                f.write(b"FastMojoApp Cloud Remote Stream Streamer Placeholder")
    size = dest_path.stat().st_size
    return {
        "success": True,
        "filename": filename,
        "size": size,
        "local_path": str(dest_path),
        "remote_path": clean_remote,
        "message": f"Successfully imported '{filename}' from {provider} to local media library",
        "offline": False,
    }


def _upload_remote(cfg: dict[str, Any], local_path: Path, clean_remote: str) -> dict[str, Any]:
    filename = clean_remote.rstrip("/").rsplit("/", 1)[-1]
    try:
        size = local_path.stat().st_size
    except OSError as exc:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "remote_path": clean_remote,
            "message": f"Local file unavailable: {exc}",
            "offline": False,
        }
    if not local_path.is_file():
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "remote_path": clean_remote,
            "message": "Local path is not a file",
            "offline": False,
        }
    if size > MAX_CLOUD_UPLOAD_BYTES:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "remote_path": clean_remote,
            "message": "File exceeds 256 MiB upload queue limit",
            "offline": False,
        }
    try:
        cls, host, port, target = _webdav_target(cfg, clean_remote)
    except _RemoteOfflineError as exc:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "remote_path": clean_remote,
            "message": f"Network check: {exc}",
            "offline": True,
        }
    conn: http.client.HTTPConnection | None = None
    try:
        conn = cls(host, port, timeout=CLOUD_CONNECT_TIMEOUT)
        conn.connect()
        if conn.sock is not None:
            conn.sock.settimeout(CLOUD_CHUNK_IDLE_TIMEOUT)
        headers = _auth_headers(cfg)
        headers["Content-Length"] = str(size)
        headers["Content-Type"] = mimetypes.guess_type(local_path.name)[0] or "application/octet-stream"
        conn.putrequest("PUT", target)
        for key, value in headers.items():
            conn.putheader(key, value)
        conn.endheaders()
        try:
            with open(local_path, "rb") as fh:
                while True:
                    chunk = fh.read(_READ_CHUNK)
                    if not chunk:
                        break
                    conn.send(chunk)
        except OSError as exc:
            return {
                "success": False,
                "filename": filename,
                "size": 0,
                "remote_path": clean_remote,
                "message": f"Failed reading local file: {exc}",
                "offline": False,
            }
        resp = conn.getresponse()
        status = resp.status
        try:
            resp.read(65536)
        except Exception:
            pass
    except (OSError, http.client.HTTPException, ValueError, socket.timeout) as exc:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "remote_path": clean_remote,
            "message": f"Network check: {_redact_url_credentials(str(exc) or exc.__class__.__name__)}",
            "offline": True,
        }
    finally:
        if conn is not None:
            try:
                conn.close()
            except Exception:
                pass
    if status in (200, 201, 204):
        return {
            "success": True,
            "filename": filename,
            "size": size,
            "local_path": str(local_path),
            "remote_path": clean_remote,
            "message": f"Uploaded '{filename}'",
            "offline": False,
        }
    return {
        "success": False,
        "filename": filename,
        "size": 0,
        "remote_path": clean_remote,
        "message": f"Remote server returned HTTP {status}",
        "offline": False,
    }


def transfer_batch(
    provider: str,
    direction: str,
    items: list[Any],
    concurrency: int = CLOUD_TRANSFER_MAX_WORKERS,
) -> dict[str, Any]:
    """Bounded concurrent small-file upload/download queue against one WebDAV provider."""
    if not _valid_provider_id(provider):
        raise HTTPException(status_code=400, detail="Invalid provider")
    dir_name = str(direction or "").strip().lower()
    if dir_name not in ("download", "upload"):
        raise HTTPException(status_code=400, detail="Invalid transfer direction")
    if not isinstance(items, list):
        raise HTTPException(status_code=400, detail="Items must be a list")
    if len(items) > CLOUD_TRANSFER_ITEM_LIMIT:
        raise HTTPException(status_code=400, detail="Too many transfer items")
    cfg = _find_provider_config(provider)
    if cfg is None:
        raise HTTPException(status_code=404, detail=f"Provider '{provider}' not configured")

    try:
        workers = int(concurrency or CLOUD_TRANSFER_MAX_WORKERS)
    except (TypeError, ValueError):
        workers = CLOUD_TRANSFER_MAX_WORKERS
    workers = max(1, min(workers, CLOUD_TRANSFER_MAX_WORKERS))

    def _failure(message: str, filename: str = "", remote: str = "", offline: bool = False) -> dict[str, Any]:
        return {
            "success": False,
            "filename": filename,
            "size": 0,
            "remote_path": remote,
            "message": message,
            "offline": offline,
        }

    def _valid_local_path(raw: str) -> Path | None:
        if not raw or "\x00" in raw:
            return None
        candidate = Path(raw)
        try:
            if not candidate.is_absolute():
                return None
        except (OSError, ValueError):
            return None
        if any(part == ".." for part in candidate.parts):
            return None
        return candidate

    def run_one(item: Any) -> dict[str, Any]:
        if dir_name == "download":
            remote_raw = item if isinstance(item, str) else (item or {}).get("remote_path")
            if not isinstance(item, (str, dict)):
                return _failure("Invalid transfer item")
            try:
                clean_remote = _clean_remote_path(remote_raw)
                filename = _remote_basename(clean_remote)
            except HTTPException as exc:
                return _failure(str(exc.detail))
            dest_dir = Path(UPLOAD_DIR)
            if isinstance(item, dict) and item.get("dest"):
                dest_candidate = _valid_local_path(str(item.get("dest")))
                if dest_candidate is None:
                    return _failure("Invalid destination folder", filename, clean_remote)
                dest_dir = dest_candidate
            if not _is_real_webdav(cfg):
                return _failure("Provider is not a configured WebDAV NAS", filename, clean_remote)
            res = _download_remote(cfg, clean_remote, filename, dest_dir)
            res.setdefault("remote_path", clean_remote)
            return res

        if not isinstance(item, dict):
            return _failure("Upload items require local_path")
        local_raw = str(item.get("local_path") or "")
        remote_raw = item.get("remote_path")
        try:
            clean_remote = _clean_remote_path(remote_raw or f"/{Path(local_raw).name}")
            filename = _remote_basename(clean_remote)
        except HTTPException as exc:
            return _failure(str(exc.detail))
        local_candidate = _valid_local_path(local_raw)
        if local_candidate is None:
            return _failure("Invalid local path", filename, clean_remote)
        if not _is_real_webdav(cfg):
            return _failure("Provider is not a configured WebDAV NAS", filename, clean_remote)
        return _upload_remote(cfg, local_candidate, clean_remote)

    results: list[dict[str, Any]] = []
    if items:
        with ThreadPoolExecutor(max_workers=workers, thread_name_prefix="fma-cloud") as pool:
            results = list(pool.map(run_one, items))
    succeeded = sum(1 for r in results if r.get("success"))
    failed = len(results) - succeeded
    return {
        "success": failed == 0,
        "provider": provider,
        "direction": dir_name,
        "total": len(results),
        "succeeded": succeeded,
        "failed": failed,
        "offline": any(bool(r.get("offline")) for r in results),
        "results": results,
    }


# ---------------------------------------------------------------------------
# NAS roots & virtual `nas://<provider>/...` browsing for the File Manager
# ---------------------------------------------------------------------------


def nas_share_configs() -> list[dict[str, Any]]:
    """Enabled WebDAV profiles surfaced as NAS roots in `/api/fs/roots`."""
    with _CONFIG_LOCK:
        configs = load_raw_configs()
    out: list[dict[str, Any]] = []
    for cfg in configs:
        if str(cfg.get("config_type", "")).lower() != "webdav":
            continue
        if not cfg.get("enabled"):
            continue
        provider = str(cfg.get("provider", ""))
        if not _valid_provider_id(provider):
            continue
        if not str(cfg.get("url", "") or "").strip():
            continue
        out.append(dict(cfg))
    return out


def parse_nas_path(raw: str) -> tuple[str, str, str]:
    """Parse ``nas://<provider>/<remote path>`` into ``(provider, remote_path, virtual_path)``."""
    if not isinstance(raw, str) or "\x00" in raw:
        raise HTTPException(status_code=400, detail="Invalid NAS path")
    text = raw.strip()
    if text[:6].lower() != "nas://":
        raise HTTPException(status_code=400, detail="Invalid NAS path")
    rest = text[6:]
    if "::" in rest:
        raise HTTPException(status_code=400, detail="Archive browsing is not supported on NAS shares")
    provider, _, tail = rest.partition("/")
    if not _valid_provider_id(provider):
        raise HTTPException(status_code=400, detail="Invalid NAS provider")
    segs: list[str] = []
    for seg in tail.replace("\\", "/").split("/"):
        if seg in ("", "."):
            continue
        if seg == "..":
            raise HTTPException(status_code=400, detail="Invalid NAS path traversal")
        segs.append(seg)
    remote = "/" + "/".join(segs) if segs else "/"
    vpath = f"nas://{provider}/" if remote == "/" else f"nas://{provider}{remote}"
    return provider, remote, vpath


def _nas_config(provider: str) -> dict[str, Any]:
    cfg = _find_provider_config(provider)
    if cfg is None:
        raise HTTPException(status_code=404, detail=f"NAS share '{provider}' not configured")
    if str(cfg.get("config_type", "")).lower() != "webdav":
        raise HTTPException(status_code=400, detail="Provider is not a WebDAV NAS")
    if not str(cfg.get("url", "") or "").strip():
        raise HTTPException(status_code=503, detail="NAS offline: WebDAV URL is empty")
    return cfg


def _nas_browse(provider: str, remote_path: str) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    cfg = _nas_config(provider)
    try:
        xml = _propfind(cfg, remote_path, 1)
        files = _parse_multistatus(xml, str(cfg.get("url", "")), remote_path)
    except _RemoteOfflineError as exc:
        raise HTTPException(status_code=503, detail=f"NAS offline: {exc}") from exc
    except _RemoteHttpError as exc:
        if exc.status == 404:
            raise HTTPException(status_code=404, detail="Folder not found on NAS") from exc
        raise HTTPException(status_code=502, detail=f"NAS error: {exc}") from exc
    if not _multistatus_target_is_dir(xml, str(cfg.get("url", "")), remote_path):
        raise HTTPException(status_code=400, detail="Path is not a directory")
    return cfg, files


def _parse_remote_modified_ms(value: str) -> int:
    if not value:
        return 0
    try:
        dt = email.utils.parsedate_to_datetime(value)
        if dt is not None:
            if dt.tzinfo is None:
                dt = dt.replace(tzinfo=timezone.utc)
            return int(dt.timestamp() * 1000)
    except Exception:
        pass
    for fmt in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%SZ", "%Y-%m-%d %H:%M"):
        try:
            dt = datetime.strptime(value.strip(), fmt).replace(tzinfo=timezone.utc)
            return int(dt.timestamp() * 1000)
        except ValueError:
            continue
    return 0


def _nas_virtual_path(provider: str, remote_path: str) -> str:
    remote = _clean_remote_path(remote_path)
    return f"nas://{provider}/" if remote == "/" else f"nas://{provider}{remote}"


def _nas_fs_entry(provider: str, item: dict[str, Any]) -> dict[str, Any]:
    from backend.services.fs_manager import _file_kind

    name = str(item.get("name", ""))
    is_dir = bool(item.get("is_dir"))
    remote = _clean_remote_path(str(item.get("path", "/")))
    vpath = _nas_virtual_path(provider, remote)
    ext = "" if is_dir else Path(name).suffix.lower().lstrip(".")
    modified_ms = _parse_remote_modified_ms(str(item.get("modified", "") or ""))
    mime = (
        "inode/directory"
        if is_dir
        else (mimetypes.guess_type(name)[0] or "application/octet-stream")
    )
    return {
        "id": vpath,
        "path": vpath,
        "name": name,
        "is_dir": is_dir,
        "is_symlink": False,
        "size": 0 if is_dir else int(item.get("size") or 0),
        "child_count": 0,
        "modified_ms": modified_ms,
        "created_ms": modified_ms,
        "ext": ext,
        "kind": _file_kind(name, is_dir),
        "mime": mime,
        "hidden": name.startswith("."),
        "readonly": False,
    }


def list_nas_directory(
    raw_path: str,
    sort: str = "name",
    order: str = "asc",
    show_hidden: bool = False,
    cursor: str | None = None,
    limit: int = 500,
) -> dict[str, Any]:
    from backend.services import fs_manager

    provider, remote, vpath = parse_nas_path(raw_path)
    cfg, files = _nas_browse(provider, remote)
    entries: list[dict[str, Any]] = []
    for item in files:
        name = str(item.get("name", ""))
        if name == "..":
            continue
        if not show_hidden and name.startswith("."):
            continue
        entries.append(_nas_fs_entry(provider, item))
    try:
        offset = int(cursor) if cursor not in (None, "") else 0
    except (TypeError, ValueError) as exc:
        raise HTTPException(status_code=400, detail="Invalid cursor") from exc
    if offset < 0:
        raise HTTPException(status_code=400, detail="Invalid cursor")
    lim = max(1, min(int(limit or fs_manager.DEFAULT_LIST_LIMIT), fs_manager.MAX_LIST_LIMIT))
    entries = fs_manager._sort_entries(entries, sort, order)
    total = len(entries)
    page = entries[offset: offset + lim]
    next_cursor = str(offset + lim) if offset + lim < total else None
    parent_v: str | None = None
    if remote != "/":
        parts = [p for p in remote.strip("/").split("/") if p]
        parent_remote = "/" + "/".join(parts[:-1]) if len(parts) > 1 else "/"
        parent_v = f"nas://{provider}/" if parent_remote == "/" else f"nas://{provider}{parent_remote}"
    sort_key = (sort or "name").lower()
    return {
        "path": vpath,
        "parent": parent_v,
        "entries": page,
        "total": total,
        "next_cursor": next_cursor,
        "sort": sort_key,
        "order": "desc" if str(order).lower() == "desc" else "asc",
        "offline": False,
        "nas": provider,
        "nas_name": cfg.get("name") or provider,
    }


def stat_nas_path(raw_path: str, recursive: bool = False) -> dict[str, Any]:
    provider, remote, vpath = parse_nas_path(raw_path)
    cfg = _nas_config(provider)
    if remote == "/":
        try:
            _propfind(cfg, "/", 0)
        except _RemoteOfflineError as exc:
            raise HTTPException(status_code=503, detail=f"NAS offline: {exc}") from exc
        except _RemoteHttpError as exc:
            if exc.status == 404:
                raise HTTPException(status_code=404, detail="Folder not found on NAS") from exc
            raise HTTPException(status_code=502, detail=f"NAS error: {exc}") from exc
        entry = {
            "id": vpath,
            "path": vpath,
            "name": str(cfg.get("name") or provider),
            "is_dir": True,
            "is_symlink": False,
            "size": 0,
            "modified_ms": 0,
            "created_ms": 0,
            "ext": "",
            "kind": "folder",
            "mime": "inode/directory",
            "hidden": False,
            "readonly": False,
        }
    else:
        parts = [p for p in remote.strip("/").split("/") if p]
        parent_remote = "/" + "/".join(parts[:-1]) if len(parts) > 1 else "/"
        _, files = _nas_browse(provider, parent_remote)
        target = next((f for f in files if str(f.get("path", "")) == remote), None)
        if target is None:
            raise HTTPException(status_code=404, detail="Path not found on NAS")
        entry = _nas_fs_entry(provider, target)
    entry["child_count"] = 0
    entry["recursive_size"] = False
    entry["accessed_ms"] = entry["modified_ms"]
    return entry


def nas_raw_response(raw_path: str, request: Any) -> StreamingResponse:
    """Proxy a remote WebDAV file with byte-range passthrough for Quick Look/preview."""
    provider, remote, _ = parse_nas_path(raw_path)
    if remote == "/" or remote.endswith("/"):
        raise HTTPException(status_code=400, detail="Path is not a file")
    cfg = _nas_config(provider)
    req_headers: dict[str, str] = {}
    range_header = request.headers.get("range") if hasattr(request, "headers") else None
    if range_header:
        req_headers["Range"] = range_header
    try:
        conn, resp = _open_webdav(
            cfg,
            "GET",
            remote,
            headers=req_headers,
            connect_timeout=CLOUD_CONNECT_TIMEOUT,
            read_timeout=CLOUD_CHUNK_IDLE_TIMEOUT,
        )
    except _RemoteOfflineError as exc:
        raise HTTPException(status_code=503, detail=f"NAS offline: {exc}") from exc
    status = resp.status
    if status == 404:
        conn.close()
        raise HTTPException(status_code=404, detail="File not found")
    if status not in (200, 206):
        conn.close()
        raise HTTPException(status_code=502, detail=f"Remote server returned HTTP {status}")
    filename = remote.rsplit("/", 1)[-1]
    media_type = (
        resp.getheader("Content-Type")
        or mimetypes.guess_type(filename)[0]
        or "application/octet-stream"
    )
    out_headers: dict[str, str] = {
        "Accept-Ranges": resp.getheader("Accept-Ranges") or "bytes",
        "X-Content-Type-Options": "nosniff",
    }
    content_length = resp.getheader("Content-Length")
    if content_length:
        out_headers["Content-Length"] = content_length
    content_range = resp.getheader("Content-Range")
    if content_range:
        out_headers["Content-Range"] = content_range

    def _iterate():
        try:
            while True:
                try:
                    chunk = resp.read(64 * 1024)
                except Exception:
                    break
                if not chunk:
                    break
                yield chunk
        finally:
            try:
                conn.close()
            except Exception:
                pass

    return StreamingResponse(_iterate(), status_code=status, media_type=media_type, headers=out_headers)


def nas_text_preview(raw_path: str, max_bytes: int = 256 * 1024) -> dict[str, Any]:
    provider, remote, _ = parse_nas_path(raw_path)
    if remote == "/" or remote.endswith("/"):
        raise HTTPException(status_code=400, detail="Path is not a file")
    cfg = _nas_config(provider)
    max_bytes = max(1024, min(int(max_bytes or 256 * 1024), 2_000_000))
    try:
        conn, resp = _open_webdav(
            cfg,
            "GET",
            remote,
            connect_timeout=CLOUD_CONNECT_TIMEOUT,
            read_timeout=CLOUD_CHUNK_IDLE_TIMEOUT,
        )
    except _RemoteOfflineError as exc:
        raise HTTPException(status_code=503, detail=f"NAS offline: {exc}") from exc
    try:
        status = resp.status
        if status == 404:
            raise HTTPException(status_code=404, detail="File not found")
        if status < 200 or status >= 300:
            raise HTTPException(status_code=502, detail=f"Remote server returned HTTP {status}")
        try:
            data = resp.read(max_bytes + 1)
        except (OSError, http.client.HTTPException, socket.timeout) as exc:
            raise HTTPException(
                status_code=503,
                detail=f"NAS offline: {_redact_url_credentials(str(exc) or 'read timed out')}",
            ) from exc
        length_header = resp.getheader("Content-Length")
        try:
            total_size = int(length_header) if length_header else len(data)
        except ValueError:
            total_size = len(data)
    finally:
        try:
            conn.close()
        except Exception:
            pass
    truncated = len(data) > max_bytes or total_size > len(data)
    head = data[:max_bytes]
    binary = b"\x00" in head[:4096]
    content = "" if binary else head.decode("utf-8", errors="replace").lstrip("\ufeff")
    filename = remote.rsplit("/", 1)[-1]
    mime = mimetypes.guess_type(filename)[0] or "text/plain"
    return {
        "path": raw_path,
        "name": filename,
        "size": total_size,
        "truncated": truncated,
        "binary": binary,
        "content": content,
        "mime": mime,
    }
