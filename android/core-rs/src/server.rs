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
use crate::system::{self, AppState};
use crate::{
    cleaner, cloud, convert_docs_media, fs_archives, fs_index, fs_jobs, fs_manager, media, party,
    pdf_core, pdf_edit, performance, transfer, vault,
};

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Percent-decodes and canonicalizes an incoming path; returns `None` for traversal tricks.
fn normalized_lock_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            decoded.push((hi << 4) | lo);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    if decoded.contains(&0) || decoded.contains(&b'\\') {
        return None;
    }
    let text = String::from_utf8(decoded).ok()?;
    if text.split('/').any(|seg| seg == "..") {
        return None;
    }
    let parts: Vec<&str> = text
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if parts.is_empty() {
        Some("/".to_string())
    } else {
        Some(format!("/{}", parts.join("/")))
    }
}

fn host_without_port(raw: &str) -> String {
    let host = raw.trim().to_ascii_lowercase();
    if host.starts_with('[') {
        return match host.find(']') {
            Some(end) => host[..=end].to_string(),
            None => host,
        };
    }
    if host.matches(':').count() == 1 {
        return host
            .rsplit_once(':')
            .map(|(h, _)| h.to_string())
            .unwrap_or(host);
    }
    host
}

fn trusted_lock_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bare = trimmed.trim_matches('[').trim_matches(']');
    if matches!(bare, "localhost" | "testclient" | "testserver") {
        return true;
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            IpAddr::V6(v6) => v6.is_loopback(),
        };
    }
    if bare.ends_with(".local") || bare.ends_with(".ts.net") {
        return true;
    }
    let machine = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    !machine.is_empty() && bare == machine
}

fn origin_allowed(origin: &str, host_header: &str, loopback_client: bool) -> bool {
    let origin = origin.trim();
    if origin.is_empty() {
        return true;
    }
    if origin.eq_ignore_ascii_case("null") {
        return false;
    }
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("").to_ascii_lowercase();
    if authority.is_empty() {
        return false;
    }
    if !host_header.trim().is_empty() && authority == host_header.trim().to_ascii_lowercase() {
        return true;
    }
    if loopback_client {
        let origin_host = host_without_port(&authority);
        return matches!(origin_host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
    }
    false
}

/// Restricts non-loopback LAN clients (and requests without peer address) to stream/watch/party/asset routes.
async fn lan_privacy_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if !state.is_lan_full_access() {
        let client_ip: Option<IpAddr> = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let loopback_client = matches!(client_ip, Some(ip) if ip.is_loopback());

        let host_header = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if !trusted_lock_host(&host_without_port(&host_header)) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "detail": "Untrusted Host header" })),
            )
                .into_response();
        }
        if let Some(site) = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
        {
            if site.trim().eq_ignore_ascii_case("cross-site") {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "detail": "Cross-site requests are not allowed" })),
                )
                    .into_response();
            }
        }
        let origin = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !origin_allowed(origin, &host_header, loopback_client) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "detail": "Cross-origin request rejected" })),
            )
                .into_response();
        }

        if !loopback_client {
            let Some(path) = normalized_lock_path(req.uri().path()) else {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "detail": "Invalid request path" })),
                )
                    .into_response();
            };
            let path = path.as_str();
            if path == "/health" || path == "/api/health" {
                return Json(json!({
                    "status": "ok",
                    "version": system::APP_VERSION,
                    "lan_locked": true,
                    "features": ["stream"],
                    "capabilities": {},
                    "storage": { "setup_completed": true, "permissions": {} }
                }))
                .into_response();
            }

            if path == "/api/party/create" {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "detail": "Host-only party route" })),
                )
                    .into_response();
            }
            if path == "/api/transfer/create"
                || (path.starts_with("/api/transfer/") && path.ends_with("/stop"))
            {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "detail": "Host-only transfer route" })),
                )
                    .into_response();
            }

            let allowed = path.starts_with("/watch/")
                || path.starts_with("/party/")
                || path.starts_with("/transfer/")
                || path.starts_with("/api/watch/")
                || path.starts_with("/api/party/")
                || path.starts_with("/api/transfer/")
                || path.starts_with("/uploads/")
                || path.starts_with("/api/media/audio-stream/")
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
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Not Found" })),
        )
            .into_response();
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
                    if file.metadata().await.map(|m| m.is_file()).unwrap_or(false) {
                        let mime = guess_mime(&candidate.to_string_lossy());
                        let stream = ReaderStream::new(file);
                        return ([(header::CONTENT_TYPE, mime)], Body::from_stream(stream))
                            .into_response();
                    }
                }
            } else if is_static_path {
                return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
            }
            if trimmed == "assets/logo.jpeg" || trimmed == "logo.jpeg" {
                let assets_dir = dir.join("assets");
                if let Ok(mut entries) = tokio::fs::read_dir(&assets_dir).await {
                    while let Ok(Some(entry)) = entries.next_entry().await {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with("logo") && name.ends_with(".jpeg") {
                            if let Ok(file) = tokio::fs::File::open(entry.path()).await {
                                let stream = ReaderStream::new(file);
                                return (
                                    [(header::CONTENT_TYPE, "image/jpeg")],
                                    Body::from_stream(stream),
                                )
                                    .into_response();
                            }
                        }
                    }
                }
            }
            if is_static_path {
                return (StatusCode::NOT_FOUND, "Asset not found").into_response();
            }
        }
        let index_path = dir.join("index.html");
        if let Ok(html) = tokio::fs::read_to_string(index_path).await {
            return Html(inject_boot_bg(html)).into_response();
        }
    } else if is_static_path {
        return (StatusCode::NOT_FOUND, "Asset not found").into_response();
    }

    Html(inject_boot_bg(
        "<!DOCTYPE html><html><head><meta charset=\"UTF-8\"></head><body><div id=\"main\">FastMojoApp Android Core</div></body></html>".to_string(),
    ))
    .into_response()
}

fn inject_boot_bg(html: String) -> String {
    const BOOT_STYLE: &str = "<style id=\"fma-boot-bg\">html,body{background:#0B0F19;color:#F8FAFC;margin:0;height:100%}#fma-boot-splash{position:fixed;inset:0;z-index:9999;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:14px;background:#0B0F19;font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif}#fma-boot-splash .fma-boot-logo-wrap{position:relative;width:116px;height:116px;display:flex;align-items:center;justify-content:center}#fma-boot-splash .fma-boot-logo-wrap::before{content:'';position:absolute;inset:-14px;border-radius:36px;background:radial-gradient(circle,rgba(99,102,241,.38) 0%,rgba(99,102,241,0) 70%);animation:fmaLogoGlow 1.9s ease-in-out infinite}#fma-boot-splash img{position:relative;width:112px;height:112px;border-radius:26px;object-fit:cover;box-shadow:0 14px 40px rgba(0,0,0,.55)}#fma-boot-splash .fma-boot-title{font-size:20px;font-weight:700;letter-spacing:-.02em;color:#F8FAFC}#fma-boot-splash .fma-boot-sub{font-size:13px;color:#94A3B8}#fma-boot-splash .fma-boot-ver{margin-top:2px;padding:3px 10px;border-radius:999px;font-size:11px;font-weight:600;letter-spacing:.04em;color:#C7D2FE;background:rgba(99,102,241,.16);border:1px solid rgba(99,102,241,.35)}@keyframes fmaLogoGlow{0%,100%{transform:scale(.94);opacity:.55}50%{transform:scale(1.06);opacity:1}}@media (prefers-reduced-motion:reduce){#fma-boot-splash .fma-boot-logo-wrap::before{animation:none;opacity:.6}}</style>";
    const BOOT_CHIME: &str = "<script id=\"fma-boot-chime\">(function(){try{if(localStorage.getItem('fma_boot_sound')==='0')return;if(sessionStorage.getItem('fma_boot_chime_played')==='1')return;var Ctx=window.AudioContext||window.webkitAudioContext;if(!Ctx)return;var ctx=new Ctx();var now=ctx.currentTime+0.02;[523.25,659.25,783.99].forEach(function(freq,i){var osc=ctx.createOscillator();var g=ctx.createGain();osc.type='sine';osc.frequency.setValueAtTime(freq,now+i*0.09);g.gain.setValueAtTime(0.0001,now+i*0.09);g.gain.exponentialRampToValueAtTime(0.045,now+i*0.09+0.035);g.gain.exponentialRampToValueAtTime(0.0001,now+i*0.09+0.55);osc.connect(g);g.connect(ctx.destination);osc.start(now+i*0.09);osc.stop(now+i*0.09+0.6)});if(ctx.state==='running'){sessionStorage.setItem('fma_boot_chime_played','1');}else if(ctx.resume){ctx.resume().then(function(){if(ctx.state==='running')sessionStorage.setItem('fma_boot_chime_played','1');}).catch(function(){});}}catch(_){}})();</script>";
    if html.contains("id=\"fma-boot-bg\"") {
        return html;
    }
    let mut out = if let Some(pos) = html.find("</head>") {
        let mut s = String::with_capacity(html.len() + BOOT_STYLE.len());
        s.push_str(&html[..pos]);
        s.push_str(BOOT_STYLE);
        s.push_str(&html[pos..]);
        s
    } else {
        html
    };
    if let Some(pos) = out.find("<div id=\"main\"></div>") {
        let markup = format!(
            "<div id=\"main\"></div><div id=\"fma-boot-splash\" role=\"img\" aria-label=\"FastMojoApp\"><div class=\"fma-boot-logo-wrap\"><img src=\"/assets/logo.jpeg\" alt=\"FastMojoApp\"></div><div class=\"fma-boot-title\">FastMojoApp</div><div class=\"fma-boot-sub\">Media &middot; Converter &middot; Vault</div><div class=\"fma-boot-ver\">v{}</div></div>",
            crate::system::APP_VERSION
        );
        let mut s = String::with_capacity(out.len() + markup.len() + BOOT_CHIME.len());
        s.push_str(&out[..pos]);
        s.push_str(&markup);
        s.push_str(BOOT_CHIME);
        s.push_str(&out[pos + "<div id=\"main\"></div>".len()..]);
        out = s;
    }
    out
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
        .route(
            "/api/system/storage",
            get(system::get_storage).post(system::update_storage),
        )
        .route("/api/system/pick-folder", post(system::pick_folder))
        .route("/api/system/pick-file", post(system::pick_file))
        .route("/api/system/pick-files", post(system::pick_files))
        .route(
            "/api/settings",
            get(system::get_settings).patch(system::patch_settings),
        )
        .route(
            "/api/system/projector",
            get(system::get_projector).post(system::toggle_projector),
        )
        .route("/api/system/check-update", get(system::check_update))
        .route(
            "/api/system/download-update",
            post(system::start_update_download),
        )
        .route(
            "/api/system/download-update/status",
            get(system::get_update_download_status),
        )
        .route(
            "/api/system/install-update",
            post(system::install_downloaded_update),
        )
        .route("/api/events", get(system::sse_events))
        // Task 3: Media & Movie Party routes
        .route(
            "/api/media/upload",
            post(media::upload_media).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/media/list", get(media::list_media))
        .route("/api/media/local-folders", get(media::list_local_folders))
        .route(
            "/api/media/local-folders/request-permission",
            post(media::request_local_media_permission),
        )
        .route(
            "/api/media/local-folders/add-root",
            post(media::add_local_media_root),
        )
        .route(
            "/api/media/local-folders/{folder_id}",
            get(media::list_local_folder_items),
        )
        .route(
            "/api/media/local-item/{item_id}",
            get(media::get_local_media_item),
        )
        .route(
            "/api/media/local-tracks/{item_id}",
            get(media::get_local_media_tracks),
        )
        .route(
            "/api/media/local-subtitles/{item_id}",
            get(media::get_local_media_subtitles),
        )
        .route(
            "/api/media/local-audio-stream/{item_id}",
            get(media::stream_local_audio_only),
        )
        .route(
            "/api/media/local-thumb/{item_id}",
            get(media::get_local_media_thumb),
        )
        .route(
            "/api/media/local-stream/{item_id}",
            get(media::stream_local_media),
        )
        .route("/api/media/local-favorite", post(media::set_local_favorite))
        .route("/api/media/local-trash", post(media::trash_local_media))
        .route("/api/media/system-trash", get(media::list_system_trash))
        .route(
            "/api/media/system-trash/restore",
            post(media::restore_system_trash),
        )
        .route("/api/media/tracks/{filename}", get(media::get_media_tracks))
        .route(
            "/api/media/subtitles/{filename}",
            get(media::get_media_subtitles),
        )
        .route(
            "/api/media/audio-stream/{filename}",
            get(media::stream_media_audio_only),
        )
        .route("/uploads/{filename}", get(media::serve_media))
        .route("/api/media/delete/{filename}", delete(media::delete_media))
        .route("/api/media/rename/{old_name}", post(media::rename_media))
        .route("/api/media/trim", post(media::trim_media))
        .route(
            "/api/stream/normal/enable",
            post(party::enable_normal_stream),
        )
        .route(
            "/api/stream/normal/disable",
            post(party::disable_normal_stream),
        )
        .route("/api/watch/{filename}", get(party::watch_stream_meta))
        .route("/api/party/create", post(party::create_party))
        .route("/api/party/{party_id}/info", get(party::party_info))
        .route("/api/party/{party_id}/join", post(party::party_join))
        .route("/api/party/{party_id}/state", get(party::party_state))
        .route("/api/party/{party_id}/control", post(party::party_control))
        .route("/api/party/{party_id}/events", get(party::party_events))
        // Direct LAN Wi-Fi File Transfer (5-min QR / 6-digit PIN)
        .route("/api/transfer/create", post(transfer::create_transfer))
        .route(
            "/api/transfer/{session_id}/info",
            get(transfer::transfer_info),
        )
        .route(
            "/api/transfer/{session_id}/join",
            post(transfer::join_transfer),
        )
        .route(
            "/api/transfer/{session_id}/files",
            get(transfer::list_files),
        )
        .route(
            "/api/transfer/{session_id}/upload",
            post(transfer::upload_files).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/transfer/{session_id}/download/{file_id}",
            get(transfer::download_file),
        )
        .route(
            "/api/transfer/{session_id}/stop",
            post(transfer::stop_transfer),
        )
        // Task 4: Knowledge Vault, Backup & Cloud routes
        .route("/api/backup/export", get(system::export_backup))
        .route("/api/vault/list", get(vault::list_vault))
        .route("/api/vault/read", get(vault::read_vault))
        .route("/api/vault/create", post(vault::create_vault))
        .route("/api/vault/write", post(vault::write_vault))
        .route("/api/vault/rename", post(vault::rename_vault))
        .route("/api/vault/delete", post(vault::delete_vault))
        .route("/api/vault/search", get(vault::search_vault))
        .route("/api/vault/snapshots", get(vault::list_snapshots))
        .route(
            "/api/vault/snapshots/restore",
            post(vault::restore_snapshot),
        )
        .route(
            "/api/vault/keep",
            get(vault::get_keep_notes).post(vault::save_keep_notes),
        )
        .route("/api/vault/tags", get(vault::list_tags))
        .route("/api/vault/daily", post(vault::daily_note))
        .route("/api/vault/templates", get(vault::list_templates))
        .route("/api/vault/templates/apply", post(vault::apply_template))
        .route("/api/vault/export", get(vault::export_vault))
        .route(
            "/api/vault/import",
            post(vault::import_vault).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/vault/ai/ask", post(vault::ask_ai))
        .route("/api/cloud/configs", get(cloud::list_configs))
        .route("/api/cloud/configs/{provider}", post(cloud::save_config))
        .route("/api/cloud/test/{provider}", post(cloud::test_connection))
        .route("/api/cloud/browse/{provider}", get(cloud::browse_remote))
        .route("/api/cloud/import", post(cloud::import_remote))
        .route("/api/cloud/transfer", post(cloud::transfer_batch))
        // Task 5: File & Format Converter routes
        .route(
            "/api/convert",
            post(convert_docs_media::convert_file).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/convert/formats",
            get(convert_docs_media::convert_formats),
        )
        .route("/api/convert/list", get(convert_docs_media::convert_list))
        .route(
            "/api/convert/batch-zip",
            get(convert_docs_media::download_batch_zip),
        )
        .route(
            "/api/convert/download/{filename}",
            get(convert_docs_media::download_converted),
        )
        .route(
            "/api/convert/delete/{filename}",
            delete(convert_docs_media::delete_converted),
        )
        .route(
            "/api/convert/jobs",
            post(convert_docs_media::create_convert_job).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/convert/jobs/{job_id}",
            get(convert_docs_media::read_convert_job),
        )
        .route(
            "/api/convert/jobs/{job_id}/cancel",
            post(convert_docs_media::cancel_convert_job),
        )
        // Task 6: PDF Studio 23 endpoints (Apache-2.0 PDFium + pure-Rust lopdf/ECDSA + ML Kit OCR)
        .route(
            "/api/pdf/inspect",
            post(pdf_core::pdf_inspect).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/images-to-pdf",
            post(pdf_core::pdf_images_to_pdf).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/merge",
            post(pdf_edit::pdf_merge).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/organize",
            post(pdf_edit::pdf_organize).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/page-numbers",
            post(pdf_edit::pdf_page_numbers).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/stamp-image",
            post(pdf_edit::pdf_stamp_image).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/annotate-text",
            post(pdf_edit::pdf_annotate_text).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/ocr",
            post(pdf_core::pdf_ocr).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/apply-cards",
            post(pdf_edit::pdf_apply_cards).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/markup",
            post(pdf_edit::pdf_markup).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/security-meta",
            post(pdf_edit::pdf_security_meta).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/split-zip",
            post(pdf_edit::pdf_split_zip).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/render-page",
            post(pdf_core::pdf_render_page).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/thumbnails",
            post(pdf_core::pdf_thumbnails).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/search",
            post(pdf_core::pdf_search).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/compress",
            post(pdf_edit::pdf_compress).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/compare",
            post(pdf_core::pdf_compare).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/forms/inspect",
            post(pdf_edit::pdf_forms_inspect).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/forms/apply",
            post(pdf_edit::pdf_forms_apply).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/cert/sign",
            post(pdf_edit::pdf_cert_sign).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/cert/inspect",
            post(pdf_edit::pdf_cert_inspect).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/standards",
            post(pdf_edit::pdf_standards).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/pdf/guided-pipeline",
            post(pdf_edit::pdf_guided_pipeline).layer(DefaultBodyLimit::disable()),
        )
        // Phase A File Manager routes (local-only via lan_privacy_guard)
        .route("/api/cleaner/scan", get(cleaner::cleaner_scan))
        .route("/api/cleaner/duplicates", get(cleaner::cleaner_duplicates))
        .route("/api/cleaner/leftovers", get(cleaner::cleaner_leftovers))
        .route(
            "/api/cleaner/leftovers/delete",
            post(cleaner::cleaner_leftovers_delete),
        )
        .route(
            "/api/performance/snapshot",
            get(performance::performance_snapshot),
        )
        .route(
            "/api/performance/ports",
            get(performance::performance_ports),
        )
        .route(
            "/api/performance/locks",
            get(performance::performance_locks),
        )
        .route(
            "/api/performance/startup",
            get(performance::performance_startup),
        )
        .route("/api/fs/roots", get(fs_manager::fs_roots))
        .route(
            "/api/fs/category-counts",
            get(fs_manager::fs_category_counts),
        )
        .route("/api/fs/list", get(fs_manager::fs_list))
        .route("/api/fs/stat", get(fs_manager::fs_stat))
        .route("/api/fs/mkdir", post(fs_manager::fs_mkdir))
        .route("/api/fs/rename", post(fs_manager::fs_rename))
        .route("/api/fs/copy", post(fs_manager::fs_copy))
        .route("/api/fs/move", post(fs_manager::fs_move))
        .route("/api/fs/delete", post(fs_manager::fs_delete))
        .route("/api/fs/journal", get(fs_manager::fs_journal))
        .route("/api/fs/trash", get(fs_manager::fs_trash_list))
        .route("/api/fs/trash/restore", post(fs_manager::fs_trash_restore))
        .route("/api/fs/trash/delete", post(fs_manager::fs_trash_delete))
        .route("/api/fs/trash/empty", post(fs_manager::fs_trash_empty))
        .route("/api/fs/undo", post(fs_manager::fs_undo))
        .route("/api/fs/redo", post(fs_manager::fs_redo))
        .route("/api/fs/raw", get(fs_manager::fs_raw))
        .route("/api/fs/thumbnail", get(fs_manager::fs_thumbnail))
        .route("/api/fs/text", get(fs_manager::fs_text))
        .route(
            "/api/fs/office-preview",
            get(crate::fs_office::fs_office_preview),
        )
        .route(
            "/api/fs/office-media",
            get(crate::fs_office::fs_office_media),
        )
        .route("/api/fs/pdf-info", get(crate::pdf_core::fs_pdf_info))
        .route("/api/fs/pdf-page", get(crate::pdf_core::fs_pdf_page))
        // Phase C File Manager routes (index/search + virtual archive browsing; local-only)
        .route("/api/fs/search", get(fs_index::fs_search))
        .route("/api/fs/index/status", get(fs_index::fs_index_status))
        .route("/api/fs/index/rebuild", post(fs_index::fs_index_rebuild))
        .route("/api/fs/index/config", post(fs_index::fs_index_config))
        .route(
            "/api/fs/archive/extract",
            post(fs_archives::fs_archive_extract),
        )
        // Phase B File Manager routes (local-only via lan_privacy_guard)
        .route("/api/fs/jobs/copy", post(fs_jobs::fs_jobs_copy))
        .route("/api/fs/jobs/move", post(fs_jobs::fs_jobs_move))
        .route("/api/fs/jobs/delete", post(fs_jobs::fs_jobs_delete))
        .route("/api/fs/jobs", get(fs_jobs::fs_jobs_list))
        .route("/api/fs/jobs/{job_id}", get(fs_jobs::fs_jobs_get))
        .route("/api/fs/jobs/{job_id}/pause", post(fs_jobs::fs_jobs_pause))
        .route(
            "/api/fs/jobs/{job_id}/resume",
            post(fs_jobs::fs_jobs_resume),
        )
        .route(
            "/api/fs/jobs/{job_id}/cancel",
            post(fs_jobs::fs_jobs_cancel),
        )
        .route(
            "/api/fs/jobs/{job_id}/resolve",
            post(fs_jobs::fs_jobs_resolve),
        )
        .route("/api/fs/batch-rename", post(fs_jobs::fs_batch_rename))
        .route("/api/fs/shelf", get(fs_jobs::fs_shelf_list))
        .route("/api/fs/shelf/add", post(fs_jobs::fs_shelf_add))
        .route("/api/fs/shelf/remove", post(fs_jobs::fs_shelf_remove))
        .route("/api/fs/shelf/clear", post(fs_jobs::fs_shelf_clear))
        .route("/api/fs/shelf/copy", post(fs_jobs::fs_shelf_copy))
        .route("/api/fs/shelf/move", post(fs_jobs::fs_shelf_move))
        .route("/api/fs/shelf/zip", post(fs_jobs::fs_shelf_zip))
        .route("/api/fs/shelf/convert", post(fs_jobs::fs_shelf_convert))
        .route("/api/fs/shelf/transfer", post(fs_jobs::fs_shelf_transfer))
        .route("/api/fs/quick-share", post(fs_jobs::fs_quick_share))
        .fallback(spa_or_404)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            lan_privacy_guard,
        ))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::inject_boot_bg;

    #[test]
    fn inject_boot_bg_adds_dark_style_once() {
        let raw = "<!DOCTYPE html><html><head><title>App</title></head><body><div id=\"main\"></div></body></html>".to_string();
        let once = inject_boot_bg(raw);
        assert!(once.contains("id=\"fma-boot-bg\""));
        assert!(once.contains("#0B0F19"));
        let twice = inject_boot_bg(once.clone());
        assert_eq!(once, twice);
    }
}
