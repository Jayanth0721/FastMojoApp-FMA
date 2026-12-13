"""Movie Party room state, auth-free LAN normal streaming, and Windows keep-awake service."""

from __future__ import annotations

import ctypes
import os
import secrets
import socket
import sys
import threading
import time
from dataclasses import dataclass, field
from typing import Any
from urllib.parse import quote

from fastapi import HTTPException

from backend.config import UPLOAD_DIR, safe_filename, safe_resolve
from backend.services.qr_svg import render_qr_svg
from backend.services.storage_db import publish_event

PARTY_JOIN_TTL_SEC = 300  # 5 minutes validity for QR / OTP join codes
PARTY_COOKIE_NAME = "fastmojo_party_token"

# Windows SetThreadExecutionState flags
_ES_SYSTEM_REQUIRED = 0x00000001
_ES_DISPLAY_REQUIRED = 0x00000002
_ES_AWAYMODE_REQUIRED = 0x00000040
_ES_CONTINUOUS = 0x80000000

_LOCK = threading.Lock()
_PARTIES: dict[str, "PartySession"] = {}
_NORMAL_STREAMS: dict[str, float] = {}  # filename -> enabled_at epoch
_MANUAL_PROJECTOR_ACTIVE = False
_WIN_AWAKE_ACTIVE = False


def _now() -> float:
    return time.time()


def detect_lan_ip() -> str:
    """Return best-effort local Wi-Fi / LAN IPv4 address without sending network packets."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.settimeout(0.25)
            sock.connect(("192.168.1.1", 80))
            ip = sock.getsockname()[0]
            if ip and not ip.startswith("127.") and not ip.startswith("169.254."):
                return ip
    except OSError:
        pass
    try:
        _, _, ips = socket.gethostbyname_ex(socket.gethostname())
        for ip in ips:
            if ip and "." in ip and not ip.startswith("127.") and not ip.startswith("169.254."):
                return ip
    except OSError:
        pass
    return "127.0.0.1"


def resolve_lan_base_url(host_header: str = "", default_port: int = 8000) -> tuple[str, str]:
    """Build reachable ``http://<lan_ip>:<port>`` origin for QR codes and TV/mobile links."""
    lan_ip = detect_lan_ip()
    port = default_port
    scheme = "http"
    raw = (host_header or "").strip()
    if raw:
        if ":" in raw and not raw.startswith("["):
            host_part, _, port_part = raw.rpartition(":")
            if port_part.isdigit():
                port = int(port_part)
        else:
            host_part = raw
        if host_part and host_part not in ("127.0.0.1", "localhost", "0.0.0.0"):
            if (scheme == "http" and port == 80) or (scheme == "https" and port == 443):
                return f"{scheme}://{host_part}", lan_ip
            return f"{scheme}://{host_part}:{port}", lan_ip
    if port == 80:
        return f"http://{lan_ip}", lan_ip
    return f"http://{lan_ip}:{port}", lan_ip


def _apply_windows_execution_state(keep_awake: bool) -> tuple[bool, bool]:
    """Call Win32 ``SetThreadExecutionState`` safely; returns ``(supported, active)``."""
    global _WIN_AWAKE_ACTIVE
    if sys.platform != "win32":
        _WIN_AWAKE_ACTIVE = keep_awake
        return False, keep_awake
    try:
        kernel32 = ctypes.windll.kernel32
        if keep_awake:
            res = kernel32.SetThreadExecutionState(
                _ES_CONTINUOUS | _ES_SYSTEM_REQUIRED | _ES_AWAYMODE_REQUIRED
            )
            if res == 0:
                res = kernel32.SetThreadExecutionState(_ES_CONTINUOUS | _ES_SYSTEM_REQUIRED)
            _WIN_AWAKE_ACTIVE = res != 0
        else:
            kernel32.SetThreadExecutionState(_ES_CONTINUOUS)
            _WIN_AWAKE_ACTIVE = False
        return True, _WIN_AWAKE_ACTIVE
    except Exception:
        _WIN_AWAKE_ACTIVE = False
        return False, False


def _sync_keep_awake_locked() -> tuple[bool, bool]:
    any_party_proj = any((not p.stopped) and p.projector_mode for p in _PARTIES.values())
    needed = _MANUAL_PROJECTOR_ACTIVE or any_party_proj
    return _apply_windows_execution_state(needed)


def set_manual_projector_mode(enabled: bool) -> dict[str, Any]:
    """Toggle Windows system keep-awake for silent background casting/streaming."""
    global _MANUAL_PROJECTOR_ACTIVE
    with _LOCK:
        _MANUAL_PROJECTOR_ACTIVE = bool(enabled)
        supported, active = _sync_keep_awake_locked()
    return {
        "success": True,
        "enabled": _MANUAL_PROJECTOR_ACTIVE,
        "windows_supported": supported,
        "keep_awake_active": active,
    }


def get_projector_status() -> dict[str, Any]:
    with _LOCK:
        any_party = any((not p.stopped) and p.projector_mode for p in _PARTIES.values())
        return {
            "enabled": _MANUAL_PROJECTOR_ACTIVE or any_party,
            "manual_enabled": _MANUAL_PROJECTOR_ACTIVE,
            "windows_supported": sys.platform == "win32",
            "keep_awake_active": _WIN_AWAKE_ACTIVE,
        }


def _gen_party_id() -> str:
    alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
    for _ in range(16):
        code = "".join(secrets.choice(alphabet) for _ in range(6))
        if code not in _PARTIES:
            return code
    return secrets.token_hex(3).upper()


def _gen_otp() -> str:
    return f"{secrets.randbelow(1_000_000):06d}"


@dataclass
class PartySession:
    party_id: str
    filename: str
    auth_mode: str  # "qr" | "otp"
    otp: str
    qr_token: str
    host_secret: str
    created_at: float
    expires_at: float
    is_playing: bool = True
    position_sec: float = 0.0
    updated_at: float = 0.0
    playback_rate: float = 1.0
    duration_sec: float = 0.0
    audio_track: int = 0
    projector_mode: bool = False
    stopped: bool = False
    viewer_tokens: set[str] = field(default_factory=set)
    guests: dict[str, float] = field(default_factory=dict)

    def current_position(self, now: float | None = None) -> float:
        t = _now() if now is None else now
        if self.stopped:
            return max(0.0, self.position_sec)
        pos = self.position_sec
        if self.is_playing and t > self.updated_at:
            pos += (t - self.updated_at) * max(0.25, self.playback_rate)
        if self.duration_sec > 0:
            pos = min(pos, self.duration_sec)
        return max(0.0, round(pos, 3))

    def prune_stale_guests(self, now: float | None = None) -> int:
        t = _now() if now is None else now
        stale = [tok for tok, seen in self.guests.items() if t - seen > 45.0]
        for tok in stale:
            self.guests.pop(tok, None)
        return len(self.guests)

    def to_sync_payload(self, now: float | None = None) -> dict[str, Any]:
        t = _now() if now is None else now
        rem_join = max(0, int(round(self.expires_at - t)))
        return {
            "party_id": self.party_id,
            "filename": self.filename,
            "auth_mode": self.auth_mode,
            "is_playing": self.is_playing and not self.stopped,
            "position_sec": self.current_position(t),
            "playback_rate": self.playback_rate,
            "duration_sec": self.duration_sec,
            "audio_track": self.audio_track,
            "projector_mode": self.projector_mode,
            "stopped": self.stopped,
            "expires_in_sec": rem_join,
            "viewer_count": self.prune_stale_guests(t),
            "server_ts": t,
        }


def _verify_upload_exists(filename: str) -> str:
    clean_name = safe_filename(filename)
    file_path = safe_resolve(UPLOAD_DIR, clean_name)
    if not file_path.exists() or not file_path.is_file():
        raise HTTPException(status_code=404, detail="Media file not found")
    return clean_name


# ---- Auth-Free Normal Wireless Streaming ----


def enable_normal_stream(filename: str, host_header: str = "") -> dict[str, Any]:
    """Enable zero-auth LAN streaming for one media file and return watch URL + QR SVG."""
    clean_name = _verify_upload_exists(filename)
    with _LOCK:
        _NORMAL_STREAMS[clean_name] = _now()
    base_url, lan_ip = resolve_lan_base_url(host_header)
    encoded = quote(clean_name)
    watch_url = f"{base_url}/watch/{encoded}"
    stream_url = f"{base_url}/uploads/{encoded}"
    return {
        "success": True,
        "filename": clean_name,
        "lan_ip": lan_ip,
        "watch_url": watch_url,
        "stream_url": stream_url,
        "qr_svg": render_qr_svg(watch_url, pixel_size=200),
    }


def disable_normal_stream(filename: str) -> dict[str, Any]:
    clean_name = safe_filename(filename)
    with _LOCK:
        _NORMAL_STREAMS.pop(clean_name, None)
    return {"success": True, "filename": clean_name}


def get_watch_stream_info(filename: str, host_header: str = "") -> dict[str, Any]:
    """Return metadata for standalone auth-free ``/watch/{filename}`` player."""
    clean_name = _verify_upload_exists(filename)
    with _LOCK:
        # In desktop LAN lock mode, require explicit Normal Stream activation unless localhost
        lan_locked = os.environ.get("FASTMOJO_DESKTOP_LAN_LOCK") == "1"
        allowed = clean_name in _NORMAL_STREAMS
    if lan_locked and not allowed:
        raise HTTPException(status_code=403, detail="Normal LAN stream has been stopped by host")
    base_url, lan_ip = resolve_lan_base_url(host_header)
    encoded = quote(clean_name)
    return {
        "filename": clean_name,
        "stream_url": f"/uploads/{encoded}",
        "watch_url": f"{base_url}/watch/{encoded}",
        "lan_ip": lan_ip,
        "auth_required": False,
    }


# ---- Movie Party Lifecycle ----


def create_party(
    filename: str,
    auth_mode: str = "qr",
    position_sec: float = 0.0,
    is_playing: bool = True,
    duration_sec: float = 0.0,
    audio_track: int = 0,
    projector_mode: bool = False,
    host_header: str = "",
) -> dict[str, Any]:
    """Create a Movie Party with 5-minute join expiry (QR or 6-digit OTP)."""
    clean_name = _verify_upload_exists(filename)
    mode = "otp" if (auth_mode or "").strip().lower() == "otp" else "qr"
    now = _now()
    with _LOCK:
        party_id = _gen_party_id()
        session = PartySession(
            party_id=party_id,
            filename=clean_name,
            auth_mode=mode,
            otp=_gen_otp(),
            qr_token=secrets.token_urlsafe(16),
            host_secret=secrets.token_urlsafe(20),
            created_at=now,
            expires_at=now + PARTY_JOIN_TTL_SEC,
            is_playing=bool(is_playing),
            position_sec=max(0.0, float(position_sec)),
            updated_at=now,
            duration_sec=max(0.0, float(duration_sec)),
            audio_track=max(0, int(audio_track)),
            projector_mode=bool(projector_mode),
        )
        _PARTIES[party_id] = session
        _sync_keep_awake_locked()

    base_url, lan_ip = resolve_lan_base_url(host_header)
    otp_url = f"{base_url}/party/{party_id}"
    qr_url = f"{otp_url}?tk={quote(session.qr_token)}"
    qr_svg = render_qr_svg(qr_url, pixel_size=220)
    return {
        "success": True,
        "party_id": party_id,
        "filename": clean_name,
        "auth_mode": mode,
        "otp": session.otp,
        "qr_token": session.qr_token,
        "host_secret": session.host_secret,
        "join_url": qr_url if mode == "qr" else otp_url,
        "qr_url": qr_url,
        "otp_url": otp_url,
        "qr_svg": qr_svg,
        "expires_at": session.expires_at,
        "expires_in_sec": PARTY_JOIN_TTL_SEC,
        "lan_ip": lan_ip,
        "projector_mode": session.projector_mode,
    }


def _get_party(party_id: str) -> PartySession:
    pid = (party_id or "").strip().upper()
    with _LOCK:
        session = _PARTIES.get(pid)
    if not session:
        raise HTTPException(status_code=404, detail="Movie Party not found")
    return session


def get_party_public_info(party_id: str, viewer_token: str | None = None) -> dict[str, Any]:
    """Return safe public metadata before joining (never exposes OTP/tokens)."""
    session = _get_party(party_id)
    now = _now()
    with _LOCK:
        rem = max(0, int(round(session.expires_at - now)))
        authorized = bool(viewer_token and viewer_token in session.viewer_tokens) and not session.stopped
        join_open = (not session.stopped) and (now <= session.expires_at)
        return {
            "party_id": session.party_id,
            "filename": session.filename,
            "auth_mode": session.auth_mode,
            "stopped": session.stopped,
            "join_open": join_open,
            "expires_in_sec": rem,
            "authorized": authorized,
            "stream_url": f"/uploads/{quote(session.filename)}?party={session.party_id}"
            + (f"&a={session.audio_track}" if session.audio_track > 0 else ""),
            "sync": session.to_sync_payload(now) if authorized else None,
        }


def join_party(
    party_id: str,
    otp: str = "",
    qr_token: str = "",
    existing_viewer_token: str | None = None,
) -> dict[str, Any]:
    """Validate QR token or 6-digit OTP within the 5-minute join window and issue viewer session."""
    session = _get_party(party_id)
    now = _now()
    with _LOCK:
        if session.stopped:
            raise HTTPException(status_code=410, detail="This Movie Party was ended by the host.")

        if existing_viewer_token and existing_viewer_token in session.viewer_tokens:
            session.guests[existing_viewer_token] = now
            sync = session.to_sync_payload(now)
            return {
                "success": True,
                "viewer_token": existing_viewer_token,
                "party_id": session.party_id,
                "filename": session.filename,
                "stream_url": _party_stream_url(session),
                "sync": sync,
            }

        if now > session.expires_at:
            raise HTTPException(status_code=410, detail="This 5-minute join code has expired.")

        clean_otp = "".join(ch for ch in (otp or "") if ch.isdigit())
        clean_tk = (qr_token or "").strip()

        otp_ok = bool(clean_otp) and secrets.compare_digest(clean_otp, session.otp)
        qr_ok = bool(clean_tk) and secrets.compare_digest(clean_tk, session.qr_token)
        if not (otp_ok or qr_ok):
            raise HTTPException(status_code=401, detail="Invalid 6-digit OTP or QR join ticket.")

        vtok = secrets.token_urlsafe(20)
        session.viewer_tokens.add(vtok)
        session.guests[vtok] = now
        sync = session.to_sync_payload(now)

    publish_event(f"party.{session.party_id}", sync)
    return {
        "success": True,
        "viewer_token": vtok,
        "party_id": session.party_id,
        "filename": session.filename,
        "stream_url": _party_stream_url(session),
        "sync": sync,
    }


def _party_stream_url(session: PartySession) -> str:
    url = f"/uploads/{quote(session.filename)}?party={session.party_id}"
    if session.audio_track > 0:
        url += f"&a={session.audio_track}"
    return url


def require_authorized_viewer(party_id: str, viewer_token: str | None) -> PartySession:
    session = _get_party(party_id)
    with _LOCK:
        if session.stopped:
            raise HTTPException(status_code=410, detail="Movie Party stopped by host")
        if not viewer_token or viewer_token not in session.viewer_tokens:
            raise HTTPException(status_code=401, detail="Party authentication required")
        session.guests[viewer_token] = _now()
    return session


def get_party_state(party_id: str, viewer_token: str | None = None, host_secret: str | None = None) -> dict[str, Any]:
    session = _get_party(party_id)
    now = _now()
    with _LOCK:
        is_host = bool(host_secret) and secrets.compare_digest(host_secret, session.host_secret)
        is_guest = bool(viewer_token) and viewer_token in session.viewer_tokens
        if not (is_host or is_guest):
            raise HTTPException(status_code=401, detail="Join Movie Party first")
        if is_guest and viewer_token:
            session.guests[viewer_token] = now
        return session.to_sync_payload(now)


def control_party(
    party_id: str,
    host_secret: str,
    action: str,
    position_sec: float | None = None,
    playback_rate: float | None = None,
    audio_track: int | None = None,
    duration_sec: float | None = None,
    projector_mode: bool | None = None,
    auth_mode: str | None = None,
) -> dict[str, Any]:
    """Apply Host-authoritative playback/projector/stop control and broadcast to guests."""
    session = _get_party(party_id)
    now = _now()
    with _LOCK:
        if not host_secret or not secrets.compare_digest(host_secret, session.host_secret):
            raise HTTPException(status_code=403, detail="Only the Movie Party host can control playback.")
        if session.stopped:
            raise HTTPException(status_code=410, detail="Movie Party already ended.")

        # Advance server clock up to `now` before applying state transition
        cur_pos = session.current_position(now)
        session.position_sec = cur_pos
        session.updated_at = now

        if duration_sec is not None and duration_sec > 0:
            session.duration_sec = float(duration_sec)
        if position_sec is not None:
            session.position_sec = max(0.0, float(position_sec))
        if playback_rate is not None and playback_rate > 0:
            session.playback_rate = float(playback_rate)
        if audio_track is not None and audio_track >= 0:
            session.audio_track = int(audio_track)
        if auth_mode in ("qr", "otp"):
            session.auth_mode = auth_mode

        act = (action or "sync").strip().lower()
        if act == "play":
            session.is_playing = True
        elif act == "pause":
            session.is_playing = False
        elif act == "projector" and projector_mode is not None:
            session.projector_mode = bool(projector_mode)
            _sync_keep_awake_locked()
        elif act == "stop":
            session.stopped = True
            session.is_playing = False
            session.projector_mode = False
            _sync_keep_awake_locked()

        if act != "stop" and projector_mode is not None and act != "projector":
            session.projector_mode = bool(projector_mode)
            _sync_keep_awake_locked()

        payload = session.to_sync_payload(now)
        payload["action"] = act

    publish_event(f"party.{session.party_id}", payload)
    return {"success": True, **payload}


def is_file_authorized_for_remote(
    filename: str,
    viewer_token: str | None = None,
    party_id: str | None = None,
) -> bool:
    """Verify remote LAN access to ``/uploads/{filename}`` when desktop LAN lock is enabled."""
    clean_name = safe_filename(filename)
    with _LOCK:
        if clean_name in _NORMAL_STREAMS:
            return True
        if party_id:
            session = _PARTIES.get(party_id.strip().upper())
            if (
                session
                and not session.stopped
                and session.filename == clean_name
                and viewer_token
                and viewer_token in session.viewer_tokens
            ):
                return True
        if viewer_token:
            for session in _PARTIES.values():
                if not session.stopped and session.filename == clean_name and viewer_token in session.viewer_tokens:
                    return True
    return False
