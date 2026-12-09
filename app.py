"""FastMojoApp FastAPI application entrypoint."""

from fastapi import FastAPI, HTTPException, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse
from fastapi.staticfiles import StaticFiles

from backend.config import (
    BASE_DIR,
    CORS_ORIGINS,
    DIOXUS_WEB_DIR,
    STATIC_DIR,
    ensure_directories,
    safe_resolve,
)
from backend.routers import cloud, convert, media, pdf, system, vault

ensure_directories()

app = FastAPI(title="FastMojoApp", version="3.2.0")

app.add_middleware(
    CORSMiddleware,
    allow_origins=CORS_ORIGINS,
    allow_origin_regex=r"^https?://(localhost|127\.0\.0\.1)(:\d+)?$",
    allow_credentials=True,
    allow_methods=["*"],
    allow_headers=["*"],
)

app.include_router(system.router)
app.include_router(media.router)
app.include_router(convert.router)
app.include_router(pdf.router)
app.include_router(vault.router)
app.include_router(cloud.router)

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

            # Special case: resolve unhashed assets/app.css to the latest hashed file or source
            if full_path in ("assets/app.css", "app.css"):
                css_dir = DIOXUS_WEB_DIR / "assets"
                if css_dir.exists():
                    hashed = sorted(
                        css_dir.glob("app*.css"),
                        key=lambda p: p.stat().st_mtime,
                        reverse=True,
                    )
                    if hashed:
                        return FileResponse(hashed[0], media_type="text/css")

            # Special case: resolve assets/logo.jpeg
            if full_path in ("assets/logo.jpeg", "logo.jpeg"):
                for logo_path in (
                    DIOXUS_WEB_DIR / "assets" / "logo.jpeg",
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
        return FileResponse(index_file)

    raise HTTPException(status_code=404, detail="SPA entrypoint not found")


if __name__ == "__main__":
    import uvicorn

    uvicorn.run(app, host="127.0.0.1", port=8000)
