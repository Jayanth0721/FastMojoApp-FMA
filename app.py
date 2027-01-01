"""FastMojoApp FastAPI application entrypoint."""

import ipaddress
import os
import posixpath
import socket
from urllib.parse import unquote, urlsplit

from fastapi import FastAPI, HTTPException, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import FileResponse, HTMLResponse, HTMLResponse, JSONResponse
from fastapi.staticfiles import StaticFiles

from backend.config import (
    BASE_DIR,
    CORS_ORIGINS,
    DIOXUS_WEB_DIR,
    STATIC_DIR,
    ensure_directories,
    safe_resolve,
)
from backend.routers import cleaner, cloud, convert, fs_manager, media, pdf, performance, system, transfer, vault
from backend.routers.system import APP_VERSION
from backend.services.storage_db import get_settings

ensure_directories()

app = FastAPI(title="FastMojoApp", version=APP_VERSION)

app.add_middleware(
    CORSMiddleware,
    allow_origins=CORS_ORIGINS,
    allow_origin_regex=r"^https?://(localhost|127\.0\.0\.1)(:\d+)?$",
    allow_credentials=True,
    allow_methods=["*"],
    allow_headers=["*"],
)


_LOOPBACK_CLIENTS = {"127.0.0.1", "::1", "localhost", "testclient", ""}
_LOOPBACK_ORIGIN_HOSTS = {"localhost", "127.0.0.1", "::1"}


def _normalized_lock_path(request: Request) -> str | None:
    """Return a canonical URL path, or ``None`` when it contains traversal tricks."""
    raw = request.scope.get("path") or request.url.path or "/"
    decoded = unquote(str(raw))
    if "\x00" in decoded or "\\" in decoded:
        return None
    if any(seg == ".." for seg in decoded.split("/")):
        return None
    norm = posixpath.normpath("/" + decoded.lstrip("/"))
    if not norm.startswith("/"):
        norm = "/" + norm
    return norm.rstrip("/") or "/"


def _host_only(value: str) -> str:
    host = (value or "").strip().lower()
    if not host:
        return ""
    if host.startswith("["):
        end = host.find("]")
        return host[: end + 1] if end != -1 else host
    if host.count(":") == 1:
        return host.rsplit(":", 1)[0]
    return host


def _is_trusted_host_header(request: Request) -> bool:
    raw = _host_only(request.headers.get("host", ""))
    host = raw.strip("[]")
    if not host:
        return False
    if host in ("localhost", "testclient", "testserver"):
        return True
    try:
        ip = ipaddress.ip_address(host)
        return bool(ip.is_loopback or ip.is_private or ip.is_link_local)
    except ValueError:
        pass
    if host.endswith(".local") or host.endswith(".ts.net"):
        return True
    machine = socket.gethostname().strip().lower()
    return bool(machine and host == machine)


def _origin_allowed(request: Request, client_host: str) -> bool:
    origin = (request.headers.get("origin") or "").strip()
    if not origin:
        return True
    if origin.lower() == "null":
        return False
    parsed = urlsplit(origin)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        return False
    host = request.headers.get("host", "").strip().lower()
    if parsed.netloc.lower() == host:
        return True
    if client_host in _LOOPBACK_CLIENTS and (parsed.hostname or "").lower() in _LOOPBACK_ORIGIN_HOSTS:
        return True
    return False


@app.middleware("http")
async def desktop_lan_stream_guard(request: Request, call_next):
    """Restrict remote Wi-Fi clients to stream/party routes when launched via desktop.py."""
    if os.environ.get("FASTMOJO_DESKTOP_LAN_LOCK") == "1" and not get_settings().get("lan_full_access", False):
        if not _is_trusted_host_header(request):
            return JSONResponse({"detail": "Untrusted Host header"}, status_code=403)
        if (request.headers.get("sec-fetch-site") or "").strip().lower() == "cross-site":
            return JSONResponse({"detail": "Cross-site requests are not allowed"}, status_code=403)
        client_host = request.client.host if request.client else ""
        if not _origin_allowed(request, client_host):
            return JSONResponse({"detail": "Cross-origin request rejected"}, status_code=403)
        if client_host not in _LOOPBACK_CLIENTS:
            path = _normalized_lock_path(request)
            if path is None:
                return JSONResponse({"detail": "Invalid request path"}, status_code=403)
            if path in ("/health", "/api/health"):
                return JSONResponse({
                    "status": "ok",
                    "version": APP_VERSION,
                    "lan_locked": True,
                    "features": ["stream"],
                    "capabilities": {},
                    "storage": {"setup_completed": True, "permissions": {}},
                })
            allowed_prefixes = (
                "/watch/",
                "/party/",
                "/transfer/",
                "/api/watch/",
                "/api/party/",
                "/api/transfer/",
                "/api/media/audio-stream/",
                "/uploads/",
                "/assets/",
                "/static/",
                "/wasm/",
            )
            allowed_exact = ("/sw.js", "/favicon.ico")
            if path == "/api/party/create":
                return JSONResponse({"detail": "Host-only party route"}, status_code=403)
            if (
                path == "/api/transfer/create"
                or (path.startswith("/api/transfer/") and path.endswith("/stop"))
            ):
                return JSONResponse(
                    {"detail": "Host-only transfer route"},
                    status_code=403,
                )
            if not (path in allowed_exact or any(path.startswith(pfx) for pfx in allowed_prefixes)):
                if path.startswith("/api/"):
                    return JSONResponse(
                        {"detail": "Workspace routes are locked to the local desktop PC. Use /watch or /party links."},
                        status_code=403,
                    )
                for p in (
                    DIOXUS_WEB_DIR / "assets" / "offline.html",
                    BASE_DIR / "frontend" / "assets" / "offline.html",
                ):
                    if p.exists():
                        return FileResponse(p, media_type="text/html", status_code=403)
                return JSONResponse({"detail": "Stream access only"}, status_code=403)
    return await call_next(request)

app.include_router(system.router)
app.include_router(media.router)
app.include_router(convert.router)
app.include_router(pdf.router)
app.include_router(vault.router)
app.include_router(cloud.router)
app.include_router(transfer.router)
app.include_router(fs_manager.router)
app.include_router(cleaner.router)
app.include_router(performance.router)

if STATIC_DIR.exists():
    app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")


@app.exception_handler(Exception)
async def handle_unhandled_error(request: Request, exc: Exception):
    """Serve Lost at Sea on unhandled browser page errors; keep JSON for API calls."""
    path = request.url.path or "/"
    if path.startswith("/api/") or path == "/api" or path.startswith("/uploads/"):
        return JSONResponse({"detail": "Internal server error"}, status_code=500)
    for p in (
        DIOXUS_WEB_DIR / "assets" / "offline.html",
        BASE_DIR / "frontend" / "assets" / "offline.html",
    ):
        if p.exists():
            return FileResponse(p, media_type="text/html", status_code=500)
    return JSONResponse({"detail": "Internal server error"}, status_code=500)


@app.get("/{full_path:path}", include_in_schema=False)
def serve_spa(full_path: str):
    """Serve Dioxus static assets and SPA index.html fallback for client routes."""
    if full_path.startswith("api/") or full_path == "api" or full_path.startswith("uploads/"):
        raise HTTPException(status_code=404, detail="Endpoint not found")

    if not DIOXUS_WEB_DIR.exists():
        offline = BASE_DIR / "frontend" / "assets" / "offline.html"
        if offline.exists():
            return FileResponse(offline, media_type="text/html", status_code=503)
        return HTMLResponse(
            "<h1>FastMojoApp — Lost at Sea</h1>"
            "<p>Frontend bundle unavailable right now.</p>",
            status_code=503,
        )

    if full_path in ("sw.js", "assets/offline.html", "assets/lost_at_sea.js"):
        asset_name = "sw.js" if full_path == "sw.js" else full_path.replace("assets/", "")
        for p in (
            DIOXUS_WEB_DIR / "assets" / asset_name,
            BASE_DIR / "frontend" / "assets" / asset_name,
        ):
            if p.exists():
                mtype = "application/javascript" if asset_name.endswith(".js") else "text/html"
                return FileResponse(p, media_type=mtype)

    if full_path:
        try:
            candidate = safe_resolve(DIOXUS_WEB_DIR, full_path)
            if candidate.exists() and candidate.is_file():
                return FileResponse(candidate)

            # Special case: resolve unhashed assets/app.css to the latest hashed CSS bundle
            if full_path in ("assets/app.css", "app.css"):
                css_dir = DIOXUS_WEB_DIR / "assets"
                if css_dir.exists():
                    hashed = sorted(
                        list(css_dir.glob("app*.css")) or list(css_dir.glob("01-base*.css")) or list(css_dir.glob("*.css")),
                        key=lambda p: p.stat().st_mtime,
                        reverse=True,
                    )
                    if hashed:
                        return FileResponse(hashed[0], media_type="text/css")

            # Special case: resolve assets/logo.jpeg (including hashed Dioxus web bundle builds)
            if full_path in ("assets/logo.jpeg", "logo.jpeg"):
                assets_dir = DIOXUS_WEB_DIR / "assets"
                hashed_logos = sorted(assets_dir.glob("logo*.jpeg")) if assets_dir.exists() else []
                for logo_path in (
                    DIOXUS_WEB_DIR / "assets" / "logo.jpeg",
                    *hashed_logos,
                    BASE_DIR / "FastMojoApp logo.jpeg",
                    BASE_DIR / "frontend" / "assets" / "logo.jpeg",
                ):
                    if logo_path.exists():
                        return FileResponse(logo_path, media_type="image/jpeg")

            # Missing static asset files with extensions should 404 rather than return index.html
            ext = candidate.suffix.lower()
            if ext in {".css", ".js", ".wasm", ".woff2", ".woff", ".map", ".png", ".jpg", ".jpeg", ".ico", ".svg", ".json", ".webp"}:
                raise HTTPException(status_code=404, detail="Static asset not found")
        except HTTPException:
            raise

    index_file = DIOXUS_WEB_DIR / "index.html"
    if index_file.exists():
        try:
            html = index_file.read_text(encoding="utf-8")
            return HTMLResponse(_inject_boot_splash(html))
        except OSError:
            return FileResponse(index_file)

    raise HTTPException(status_code=404, detail="SPA entrypoint not found")


_BOOT_SPLASH_STYLE = (
    "<style id=\"fma-boot-bg\">"
    "html,body{background:#0B0F19;color:#F8FAFC;margin:0;height:100%}"
    "#fma-boot-splash{position:fixed;inset:0;z-index:9999;display:flex;flex-direction:column;"
    "align-items:center;justify-content:center;gap:14px;background:#0B0F19;"
    "font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif}"
    "#fma-boot-splash .fma-boot-logo-wrap{position:relative;width:116px;height:116px;"
    "display:flex;align-items:center;justify-content:center}"
    "#fma-boot-splash .fma-boot-logo-wrap::before{content:'';position:absolute;inset:-14px;"
    "border-radius:36px;background:radial-gradient(circle,rgba(99,102,241,.38) 0%,rgba(99,102,241,0) 70%);"
    "animation:fmaLogoGlow 1.9s ease-in-out infinite}"
    "#fma-boot-splash img{position:relative;width:112px;height:112px;border-radius:26px;"
    "object-fit:cover;box-shadow:0 14px 40px rgba(0,0,0,.55)}"
    "#fma-boot-splash .fma-boot-title{font-size:20px;font-weight:700;letter-spacing:-.02em;color:#F8FAFC}"
    "#fma-boot-splash .fma-boot-sub{font-size:13px;color:#94A3B8}"
    "#fma-boot-splash .fma-boot-ver{margin-top:2px;padding:3px 10px;border-radius:999px;font-size:11px;font-weight:600;letter-spacing:.04em;color:#C7D2FE;background:rgba(99,102,241,.16);border:1px solid rgba(99,102,241,.35)}"
    "@keyframes fmaLogoGlow{0%,100%{transform:scale(.94);opacity:.55}50%{transform:scale(1.06);opacity:1}}"
    "@media (prefers-reduced-motion:reduce){#fma-boot-splash .fma-boot-logo-wrap::before{animation:none;opacity:.6}}"
    "</style>"
)
_BOOT_SPLASH_MARKUP = (
    "<div id=\"main\"></div>"
    "<div id=\"fma-boot-splash\" role=\"img\" aria-label=\"FastMojoApp\">"
    "<div class=\"fma-boot-logo-wrap\"><img src=\"/assets/logo.jpeg\" alt=\"FastMojoApp\"></div>"
    "<div class=\"fma-boot-title\">FastMojoApp</div>"
    "<div class=\"fma-boot-sub\">Media &middot; Converter &middot; Vault</div>"
    "<div class=\"fma-boot-ver\">v__APP_VERSION__</div>"
    "</div>"
    "<script id=\"fma-boot-chime\">"
    "(function(){"
    "try{"
    "if(localStorage.getItem('fma_boot_sound')==='0')return;"
    "if(sessionStorage.getItem('fma_boot_chime_played')==='1')return;"
    "var Ctx=window.AudioContext||window.webkitAudioContext;"
    "if(!Ctx)return;"
    "var ctx=new Ctx();"
    "var now=ctx.currentTime+0.02;"
    "var notes=[523.25,659.25,783.99];"
    "notes.forEach(function(freq,i){"
    "var osc=ctx.createOscillator();var g=ctx.createGain();"
    "osc.type='sine';osc.frequency.setValueAtTime(freq,now+i*0.09);"
    "g.gain.setValueAtTime(0.0001,now+i*0.09);"
    "g.gain.exponentialRampToValueAtTime(0.045,now+i*0.09+0.035);"
    "g.gain.exponentialRampToValueAtTime(0.0001,now+i*0.09+0.55);"
    "osc.connect(g);g.connect(ctx.destination);"
    "osc.start(now+i*0.09);osc.stop(now+i*0.09+0.6);"
    "});"
    "if(ctx.state==='running'){sessionStorage.setItem('fma_boot_chime_played','1');}"
    "else if(ctx.resume){ctx.resume().then(function(){if(ctx.state==='running')sessionStorage.setItem('fma_boot_chime_played','1');}).catch(function(){});}"
    "}catch(_){}"
    "})();"
    "</script>"
)


def _inject_boot_splash(html: str) -> str:
    """Inject a dark branded splash into empty Dioxus index.html so startup never flashes white."""
    if "id=\"fma-boot-bg\"" in html:
        return html
    if "</head>" in html:
        html = html.replace("</head>", f"{_BOOT_SPLASH_STYLE}</head>", 1)
    if "<div id=\"main\"></div>" in html:
        markup = _BOOT_SPLASH_MARKUP.replace("__APP_VERSION__", APP_VERSION)
        html = html.replace("<div id=\"main\"></div>", markup, 1)
    return html


if __name__ == "__main__":
    import uvicorn

    uvicorn.run(app, host="127.0.0.1", port=8000)
