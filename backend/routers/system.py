"""System health and capability diagnostics endpoints."""

from fastapi import APIRouter

from backend.config import CONVERT_DIR, UPLOAD_DIR, VAULT_DIR
from backend.services.converter import get_converter_capabilities
from backend.services.media import has_ffprobe, has_pillow

router = APIRouter()


def _build_health_payload() -> dict:
    return {
        "status": "ok",
        "version": "3.1.0",
        "features": ["media", "convert", "vault"],
        "capabilities": {
            **get_converter_capabilities(),
            "ffprobe": has_ffprobe(),
            "pillow": has_pillow(),
        },
        "storage": {
            "uploads": str(UPLOAD_DIR),
            "converted": str(CONVERT_DIR),
            "vault": str(VAULT_DIR),
        },
    }


@router.get("/health")
def health() -> dict:
    return _build_health_payload()


@router.get("/api/health")
def api_health() -> dict:
    return _build_health_payload()
