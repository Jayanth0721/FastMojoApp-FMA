//! Axum router assembly, fail-closed LAN privacy guard, and async WASM SPA asset server.

use std::net::{IpAddr, SocketAddr};

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::json;
use tokio_util::io::ReaderStream;

use crate::config::safe_resolve;
use crate::{media, party};
use crate::system::{self, AppState};

/// Returns `501 Not Implemented` for endpoints scheduled in Tasks 3–6, draining small request bodies cleanly.
async fn not_implemented(req: Request) -> impl IntoResponse {
    let _ = axum::body::to_bytes(req.into_body(), 8 * 1024 * 1024).await;
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "success": false,
            "error": "Android core endpoint not implemented yet (scheduled in Tasks 3-6)"
        })),
    )
}

/// Restricts non-loopback LAN clients (and requests without peer address) to stream/watch/party/asset routes.
async fn lan_privacy_guard(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if !state.is_lan_full_access() {
        let client_ip: Option<IpAddr> = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());

        if !matches!(client_ip, Some(ip) if ip.is_loopback()) {
            let path = req.uri().path();
            if path == "/health" || path == "/api/health" {
                return Json(json!({
                    "status": "ok",
                    "version": "3.2.3.1",
                    "lan_locked": true,
                    "features": ["stream"],
                    "capabilities": {},
                    "storage": { "setup_completed": true, "permissions": {} }
                }))
                .into_response();
            }

            let allowed = path.starts_with("/watch/")
                || path.starts_with("/party/")
                || path.starts_with("/api/watch/")
                || (path.starts_with("/api/party/") && path != "/api/party/create")
                || path.starts_with("/uploads/")
                || path.starts_with("/assets/")
                || path.starts_with("/static/")
                || path.starts_with("/wasm/")
                || path == "/sw.js"
                || path == "/favicon.ico";

            if !allowed {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "detail": "Workspace routes are locked to the local device. Use /watch or /party links."
                    })),
                )
                    .into_response();
            }
        }
    }
    next.run(req).await
}

/// Serves bundled Dioxus assets asynchronously via `ReaderStream` or falls back cleanly to SPA/404.
async fn spa_or_404(State(state): State<AppState>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path == "/api" || path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, Json(json!({ "detail": "Not Found" }))).into_response();
    }
    if path.starts_with("/uploads/") {
        return (StatusCode::NOT_FOUND, "Media file not found").into_response();
    }

    let is_static_path = path.starts_with("/assets/")
        || path.starts_with("/static/")
        || path.starts_with("/wasm/")
        || path == "/sw.js"
        || path == "/favicon.ico";

    let web_dir = state.inner.dirs.read().ok().and_then(|d| d.web_dir.clone());
    if let Some(dir) = web_dir {
        let trimmed = path.trim_start_matches('/');
        if !trimmed.is_empty() {
            if let Ok(candidate) = safe_resolve(&dir, trimmed) {
                if let Ok(file) = tokio::fs::File::open(&candidate).await {
                    if file
                        .metadata()
                        .await
                        .map(|m| m.is_file())
                        .unwrap_or(false)
                    {
                        let mime = guess_mime(&candidate.to_string_lossy());
                        let stream = ReaderStream::new(file);
                        return ([(header::CONTENT_TYPE, mime)], Body::from_stream(stream))
                            .into_response();
                    }
                }
            } else if is_static_path {
                return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
            }
            if is_static_path {
                return (StatusCode::NOT_FOUND, "Asset not found").into_response();
            }
        }
        let index_path = dir.join("index.html");
        if let Ok(html) = tokio::fs::read_to_string(index_path).await {
            return Html(html).into_response();
        }
    } else if is_static_path {
        return (StatusCode::NOT_FOUND, "Asset not found").into_response();
    }

    Html("<!DOCTYPE html><html><body><div id=\"main\">FastMojoApp Android Core</div></body></html>")
        .into_response()
}

fn guess_mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if lower.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if lower.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if lower.ends_with(".wasm") {
        "application/wasm"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else {
        "application/octet-stream"
    }
}

/// Builds the full FastMojoApp Android Axum router matching the desktop FastAPI surface.
pub fn build_app(state: AppState) -> Router {
    Router::new()
        // Task 1: System, Storage, Settings, Health, Projector & SSE Events (implemented)
        .route("/health", get(system::health))
        .route("/api/health", get(system::health))
        .route("/api/system/storage", get(system::get_storage).post(system::update_storage))
        .route("/api/system/pick-folder", post(system::pick_folder))
        .route("/api/settings", get(system::get_settings).patch(system::patch_settings))
        .route("/api/system/projector", get(system::get_projector).post(system::toggle_projector))
        .route("/api/events", get(system::sse_events))
        // Task 3: Media & Movie Party routes
        .route(
            "/api/media/upload",
            post(media::upload_media).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/media/list", get(media::list_media))
        .route("/api/media/tracks/{filename}", get(media::get_media_tracks))
        .route("/uploads/{filename}", get(media::serve_media))
        .route("/api/media/delete/{filename}", delete(media::delete_media))
        .route("/api/media/rename/{old_name}", post(media::rename_media))
        .route("/api/media/trim", post(media::trim_media))
        .route("/api/stream/normal/enable", post(party::enable_normal_stream))
        .route("/api/stream/normal/disable", post(party::disable_normal_stream))
        .route("/api/watch/{filename}", get(party::watch_stream_meta))
        .route("/api/party/create", post(party::create_party))
        .route("/api/party/{party_id}/info", get(party::party_info))
        .route("/api/party/{party_id}/join", post(party::party_join))
        .route("/api/party/{party_id}/state", get(party::party_state))
        .route("/api/party/{party_id}/control", post(party::party_control))
        .route("/api/party/{party_id}/events", get(party::party_events))
        // Task 4: Knowledge Vault, Backup & Cloud routes (TDD 501 stubs until Task 4)
        .route("/api/backup/export", get(not_implemented))
        .route("/api/vault/list", get(not_implemented))
        .route("/api/vault/read", get(not_implemented))
        .route("/api/vault/create", post(not_implemented))
        .route("/api/vault/write", post(not_implemented))
        .route("/api/vault/rename", post(not_implemented))
        .route("/api/vault/delete", post(not_implemented))
        .route("/api/vault/search", get(not_implemented))
        .route("/api/vault/snapshots", get(not_implemented))
        .route("/api/vault/snapshots/restore", post(not_implemented))
        .route("/api/vault/keep", get(not_implemented).post(not_implemented))
        .route("/api/vault/tags", get(not_implemented))
        .route("/api/vault/daily", post(not_implemented))
        .route("/api/vault/templates", get(not_implemented))
        .route("/api/vault/templates/apply", post(not_implemented))
        .route("/api/vault/export", get(not_implemented))
        .route("/api/vault/import", post(not_implemented))
        .route("/api/vault/ai/ask", post(not_implemented))
        .route("/api/cloud/configs", get(not_implemented))
        .route("/api/cloud/configs/{provider}", post(not_implemented))
        .route("/api/cloud/test/{provider}", post(not_implemented))
        .route("/api/cloud/browse/{provider}", get(not_implemented))
        .route("/api/cloud/import", post(not_implemented))
        // Task 5: File & Format Converter routes (TDD 501 stubs until Task 5)
        .route("/api/convert", post(not_implemented))
        .route("/api/convert/formats", get(not_implemented))
        .route("/api/convert/list", get(not_implemented))
        .route("/api/convert/batch-zip", get(not_implemented))
        .route("/api/convert/download/{filename}", get(not_implemented))
        .route("/api/convert/delete/{filename}", delete(not_implemented))
        .route("/api/convert/jobs", post(not_implemented))
        .route("/api/convert/jobs/{job_id}", get(not_implemented))
        .route("/api/convert/jobs/{job_id}/cancel", post(not_implemented))
        // Task 6: PDF Studio 23 endpoints (TDD 501 stubs until Task 6)
        .route("/api/pdf/inspect", post(not_implemented))
        .route("/api/pdf/images-to-pdf", post(not_implemented))
        .route("/api/pdf/merge", post(not_implemented))
        .route("/api/pdf/organize", post(not_implemented))
        .route("/api/pdf/page-numbers", post(not_implemented))
        .route("/api/pdf/stamp-image", post(not_implemented))
        .route("/api/pdf/annotate-text", post(not_implemented))
        .route("/api/pdf/ocr", post(not_implemented))
        .route("/api/pdf/apply-cards", post(not_implemented))
        .route("/api/pdf/markup", post(not_implemented))
        .route("/api/pdf/security-meta", post(not_implemented))
        .route("/api/pdf/split-zip", post(not_implemented))
        .route("/api/pdf/render-page", post(not_implemented))
        .route("/api/pdf/thumbnails", post(not_implemented))
        .route("/api/pdf/search", post(not_implemented))
        .route("/api/pdf/compress", post(not_implemented))
        .route("/api/pdf/compare", post(not_implemented))
        .route("/api/pdf/forms/inspect", post(not_implemented))
        .route("/api/pdf/forms/apply", post(not_implemented))
        .route("/api/pdf/cert/sign", post(not_implemented))
        .route("/api/pdf/cert/inspect", post(not_implemented))
        .route("/api/pdf/standards", post(not_implemented))
        .route("/api/pdf/guided-pipeline", post(not_implemented))
        .fallback(spa_or_404)
        .layer(middleware::from_fn_with_state(state.clone(), lan_privacy_guard))
        .with_state(state)
}
