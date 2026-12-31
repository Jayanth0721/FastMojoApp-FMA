"""Direct LAN Wi-Fi File Transfer sessions (5-minute QR / 6-digit PIN, zero internet)."""

from __future__ import annotations

import secrets
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any
from urllib.parse import quote

from fastapi import HTTPException

from backend.config import UPLOAD_DIR, safe_filename, safe_resolve
from backend.services.party import resolve_lan_base_url
from backend.services.qr_svg import render_qr_svg

TRANSFER_TTL_SEC = 300
MAX_PIN_ATTEMPTS = 5
MAX_FILE_BYTES = 512 * 1024 * 1024  # 512 MiB per transferred file
_ID_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"

_LOCK = threading.Lock()
_SESSIONS: dict[str, "TransferSession"] = {}


@dataclass
class TransferFile:
    file_id: str
    name: str
    stored_name: str
    size: int
    source: str  # "host" or "peer"
    added_at: float


@dataclass
class TransferSession:
    session_id: str
    pin: str
    qr_token: str
    session_token: str
    created_at: float
    expires_at: float
    stopped: bool = False
    failed_attempts: int = 0
    files: dict[str, TransferFile] = field(default_factory=dict)


def _prune_expired_locked(now: float) -> None:
    stale = [sid for sid, s in _SESSIONS.items() if now - s.created_at > 3600]
    for sid in stale:
        _SESSIONS.pop(sid, None)


def _new_id(length: int = 8) -> str:
    return "".join(secrets.choice(_ID_ALPHABET) for _ in range(length))


def _safe_transfer_basename(raw_name: str) -> str:
    """Strip any directory segments (``/`` or ``\\``) before strict filename validation."""
    base = str(raw_name or "").replace("\\", "/").rsplit("/", 1)[-1].strip()
    try:
        return safe_filename(base)
    except HTTPException:
        return "transfer_file.bin"


def _unique_upload_path(raw_name: str) -> tuple[str, Path]:
    clean = _safe_transfer_basename(raw_name)
    if not clean or clean in (".", ".."):
        clean = "transfer_file.bin"
    dest = safe_resolve(UPLOAD_DIR, clean)
    if not dest.exists():
        return clean, dest
    stem = dest.stem
    suffix = dest.suffix
    for idx in range(1, 1000):
        cand_name = f"{stem}_{idx}{suffix}"
        cand = safe_resolve(UPLOAD_DIR, cand_name)
        if not cand.exists():
            return cand_name, cand
    fallback = f"{stem}_{secrets.token_hex(4)}{suffix}"
    return fallback, safe_resolve(UPLOAD_DIR, fallback)


def _public_files(sess: TransferSession) -> list[dict[str, Any]]:
    ordered = sorted(sess.files.values(), key=lambda f: f.added_at, reverse=True)
    return [
        {
            "id": f.file_id,
            "name": f.name,
            "size": f.size,
            "source": f.source,
        }
        for f in ordered
    ]


def create_transfer_session(
    host_header: str = "",
    attach_files: list[str] | None = None,
) -> dict[str, Any]:
    now = time.time()
    session_id = _new_id(8)
    pin = f"{secrets.randbelow(1_000_000):06d}"
    qr_token = secrets.token_hex(16)
    session_token = secrets.token_hex(16)
    expires_at = now + TRANSFER_TTL_SEC
    sess = TransferSession(
        session_id=session_id,
        pin=pin,
        qr_token=qr_token,
        session_token=session_token,
        created_at=now,
        expires_at=expires_at,
    )
    if attach_files:
        for fname in attach_files[:25]:
            clean = _safe_transfer_basename(fname)
            try:
                resolved = safe_resolve(UPLOAD_DIR, clean)
            except Exception:
                continue
            if resolved.is_file():
                fid = _new_id(10)
                sess.files[fid] = TransferFile(
                    file_id=fid,
                    name=clean,
                    stored_name=clean,
                    size=resolved.stat().st_size,
                    source="host",
                    added_at=now,
                )

    with _LOCK:
        _prune_expired_locked(now)
        _SESSIONS[session_id] = sess

    base_url, lan_ip = resolve_lan_base_url(host_header, default_port=8000)
    join_url = f"{base_url}/transfer/{quote(session_id)}?tk={qr_token}"
    qr_svg = render_qr_svg(join_url, pixel_size=220)
    return {
        "session_id": session_id,
        "pin": pin,
        "session_token": session_token,
        "lan_ip": lan_ip,
        "expires_at": int(expires_at),
        "expires_in_sec": TRANSFER_TTL_SEC,
        "join_url": join_url,
        "qr_svg": qr_svg,
        "files": _public_files(sess),
    }


def get_transfer_info(session_id: str, token: str = "") -> dict[str, Any]:
    now = time.time()
    with _LOCK:
        sess = _SESSIONS.get(session_id)
        if not sess:
            raise HTTPException(status_code=404, detail="Transfer session not found")
        remaining = max(0, int(sess.expires_at - now))
        expired = remaining <= 0
        authed = bool(
            token
            and (
                secrets.compare_digest(token, sess.session_token)
                or secrets.compare_digest(token, sess.qr_token)
            )
        )
        return {
            "session_id": sess.session_id,
            "stopped": sess.stopped,
            "expired": expired,
            "expires_in_sec": remaining,
            "file_count": len(sess.files),
            "authorized": authed and not sess.stopped and not expired,
            "files": _public_files(sess) if (authed and not sess.stopped and not expired) else [],
        }


def join_transfer_session(session_id: str, pin: str = "", token: str = "") -> dict[str, Any]:
    now = time.time()
    with _LOCK:
        sess = _SESSIONS.get(session_id)
        if not sess:
            raise HTTPException(status_code=404, detail="Transfer session not found")
        if sess.stopped:
            raise HTTPException(status_code=410, detail="Transfer session was stopped")
        if now >= sess.expires_at:
            raise HTTPException(status_code=410, detail="Transfer PIN/QR window expired")
        if sess.failed_attempts >= MAX_PIN_ATTEMPTS:
            sess.stopped = True
            raise HTTPException(status_code=429, detail="Too many invalid PIN attempts")

        clean_pin = (pin or "").strip()
        clean_tok = (token or "").strip()
        tok_ok = bool(clean_tok and secrets.compare_digest(clean_tok, sess.qr_token))
        pin_ok = bool(clean_pin and secrets.compare_digest(clean_pin, sess.pin))
        if not (tok_ok or pin_ok):
            sess.failed_attempts += 1
            if sess.failed_attempts >= MAX_PIN_ATTEMPTS:
                sess.stopped = True
                raise HTTPException(status_code=429, detail="Too many invalid PIN attempts; session closed")
            raise HTTPException(status_code=401, detail="Invalid PIN or expired QR ticket")

        return {
            "authorized": True,
            "session_id": sess.session_id,
            "session_token": sess.session_token,
            "expires_in_sec": max(0, int(sess.expires_at - now)),
            "files": _public_files(sess),
        }


def _require_session_auth(sess: TransferSession | None, token: str, allow_host_bypass: bool = False) -> TransferSession:
    now = time.time()
    if not sess:
        raise HTTPException(status_code=404, detail="Transfer session not found")
    if sess.stopped:
        raise HTTPException(status_code=410, detail="Transfer session was stopped")
    if now >= sess.expires_at:
        raise HTTPException(status_code=410, detail="Transfer session expired")
    if allow_host_bypass:
        return sess
    clean_tok = (token or "").strip()
    if not clean_tok or not (
        secrets.compare_digest(clean_tok, sess.session_token)
        or secrets.compare_digest(clean_tok, sess.qr_token)
    ):
        raise HTTPException(status_code=401, detail="Transfer authentication required")
    return sess


def list_transfer_files(session_id: str, token: str = "", host_bypass: bool = False) -> dict[str, Any]:
    with _LOCK:
        sess = _require_session_auth(_SESSIONS.get(session_id), token, allow_host_bypass=host_bypass)
        return {
            "session_id": sess.session_id,
            "stopped": sess.stopped,
            "expires_in_sec": max(0, int(sess.expires_at - time.time())),
            "files": _public_files(sess),
        }


def register_uploaded_file(
    session_id: str,
    original_name: str,
    chunks_iter: Any,
    source: str,
    token: str = "",
    host_bypass: bool = False,
) -> dict[str, Any]:
    with _LOCK:
        _require_session_auth(_SESSIONS.get(session_id), token, allow_host_bypass=host_bypass)

    UPLOAD_DIR.mkdir(parents=True, exist_ok=True)
    stored_name, dest = _unique_upload_path(original_name)
    total = 0
    try:
        with open(dest, "wb") as out:
            for chunk in chunks_iter:
                if not chunk:
                    continue
                total += len(chunk)
                if total > MAX_FILE_BYTES:
                    raise HTTPException(status_code=413, detail="File exceeds 512 MiB transfer limit")
                out.write(chunk)
    except Exception:
        if dest.exists():
            try:
                dest.unlink()
            except OSError:
                pass
        raise

    fid = _new_id(10)
    entry = TransferFile(
        file_id=fid,
        name=stored_name,
        stored_name=stored_name,
        size=total,
        source=source,
        added_at=time.time(),
    )
    with _LOCK:
        sess = _SESSIONS.get(session_id)
        if not sess or sess.stopped:
            raise HTTPException(status_code=410, detail="Transfer session closed")
        sess.files[fid] = entry
        return {"id": fid, "name": stored_name, "size": total, "source": source}


def resolve_download_file(
    session_id: str,
    file_id: str,
    token: str = "",
    host_bypass: bool = False,
) -> tuple[str, Path]:
    with _LOCK:
        sess = _require_session_auth(_SESSIONS.get(session_id), token, allow_host_bypass=host_bypass)
        entry = sess.files.get(file_id)
        if not entry:
            raise HTTPException(status_code=404, detail="Transferred file not found")
        resolved = safe_resolve(UPLOAD_DIR, entry.stored_name)
        if not resolved.is_file():
            raise HTTPException(status_code=404, detail="File no longer exists on host")
        return entry.name, resolved


def stop_transfer_session(session_id: str) -> dict[str, Any]:
    with _LOCK:
        sess = _SESSIONS.get(session_id)
        if not sess:
            raise HTTPException(status_code=404, detail="Transfer session not found")
        sess.stopped = True
    return {"stopped": True, "session_id": session_id}
