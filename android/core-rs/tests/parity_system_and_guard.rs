//! Parity tests for System, Storage/Settings persistence, SSE events, Traversal/Filename safety, SPA/404, and Fail-Closed LAN Guard.

mod common;

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use fastmojo_core::config::{safe_filename, AppSettings};
use fastmojo_core::server::build_app;
use fastmojo_core::system::AppState;
use http_body_util::BodyExt;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn test_health_storage_settings_persistence_and_sse_parity() {
    let (base, tmp, hook_events, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Verify desktop parity defaults before patching
    let init_settings: AppSettings = client
        .get(format!("{base}/api/settings"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(init_settings.theme, "dark");
    assert_eq!(init_settings.default_export_fmt, "html");
    assert_eq!(init_settings.ollama_url, "http://127.0.0.1:11434");
    assert_eq!(init_settings.ollama_model, "llama3.2");

    for path in ["/health", "/api/health"] {
        let resp = client.get(format!("{base}{path}")).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], "0.9.103");
        assert_eq!(body["features"], json!(["media", "convert", "vault"]));
        assert!(body["capabilities"]["ffmpeg"].as_bool().unwrap());
        assert!(body["capabilities"]["pdf_editor"].as_bool().unwrap());
        assert!(body["capabilities"]["ocr"].as_bool().unwrap());
    }

    // Reject missing subdirs when create_missing = false without mutating active dirs
    let missing_dir = tmp.path().join("does_not_exist");
    let bad_create_false = client
        .post(format!("{base}/api/system/storage"))
        .json(&json!({ "workspace_root": missing_dir.to_string_lossy(), "create_missing": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_create_false.status(), 400);

    // Derive <new_root>/{uploads,converted,vault} automatically when omitted
    let custom_root = tmp.path().join("custom_ws");
    let upd = client
        .post(format!("{base}/api/system/storage"))
        .json(&json!({
            "workspace_root": custom_root.to_string_lossy(),
            "create_missing": true,
            "setup_completed": true,
            "permissions": {
                "local_storage": true,
                "media_library": true,
                "pdf_studio": true,
                "knowledge_vault": true
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(upd.status(), 200);
    assert!(custom_root.join("uploads").is_dir());
    assert!(custom_root.join("converted").is_dir());
    assert!(custom_root.join("vault").is_dir());

    // Traversal + null-byte rejection on storage update
    let bad_storage = client
        .post(format!("{base}/api/system/storage"))
        .json(&json!({ "uploads": "../escape", "create_missing": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_storage.status(), 400);
    let nul_storage = client
        .post(format!("{base}/api/system/storage"))
        .json(&json!({ "uploads": "bad\0path", "create_missing": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(nul_storage.status(), 400);

    // Benign double-dot filename works while path traversal, control chars, and separators fail
    assert_eq!(safe_filename("report..final.pdf").unwrap(), "report..final.pdf");
    assert_eq!(safe_filename("../secret.pdf"), Err(StatusCode::BAD_REQUEST));
    assert_eq!(safe_filename("dir/secret.pdf"), Err(StatusCode::BAD_REQUEST));
    assert_eq!(safe_filename("bad\nname.pdf"), Err(StatusCode::BAD_REQUEST));
    assert_eq!(safe_filename("bad\u{7f}name.pdf"), Err(StatusCode::BAD_REQUEST));
    assert_eq!(
        fastmojo_core::config::safe_resolve(&custom_root, "nested/deep/out.txt")
            .unwrap()
            .starts_with(&custom_root),
        true
    );
    assert!(fastmojo_core::config::safe_resolve(&custom_root, "../escape.txt").is_err());

    // Settings patch survives fresh AppState reload from config_home despite workspace_root switch
    let patched = client
        .patch(format!("{base}/api/settings"))
        .json(&json!({
            "theme": "flux",
            "media_language": "hin",
            "app_rating": 5,
            "vault_autosave": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(patched.status(), 200);

    let reloaded = AppState::new(tmp.path().to_path_buf(), None, None).unwrap();
    let reloaded_settings = reloaded.inner.settings.read().unwrap().clone();
    assert_eq!(reloaded_settings.theme, "flux");
    assert_eq!(reloaded_settings.media_language, "hin");
    assert_eq!(reloaded_settings.app_rating, 5);
    assert!(!reloaded_settings.vault_autosave);
    let reloaded_dirs = reloaded.inner.dirs.read().unwrap().clone();
    assert_eq!(reloaded_dirs.root, custom_root);
    assert_eq!(reloaded_dirs.uploads, custom_root.join("uploads"));

    // SSE /api/events sends connected frame in desktop wire format
    let mut sse_resp = client.get(format!("{base}/api/events")).send().await.unwrap();
    assert_eq!(sse_resp.status(), 200);
    assert!(sse_resp.headers()["content-type"].to_str().unwrap().contains("text/event-stream"));
    let first_chunk = sse_resp.chunk().await.unwrap().unwrap();
    let sse_text = String::from_utf8_lossy(&first_chunk);
    assert!(sse_text.contains("event: connected") && sse_text.contains("\"type\":\"connected\""));

    // Projector WakeLock callback parity
    let proj_on = client
        .post(format!("{base}/api/system/projector"))
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(proj_on.status(), 200);
    assert_eq!(proj_on.json::<serde_json::Value>().await.unwrap()["keep_awake_active"], true);

    let proj_off = client
        .post(format!("{base}/api/system/projector"))
        .json(&json!({ "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(proj_off.status(), 200);
    assert_eq!(hook_events.lock().unwrap().as_slice(), &[true, false]);

    // SPA routes + API 404 + missing static 404 parity
    for route in ["/", "/media", "/convert", "/vault", "/tutorial", "/settings"] {
        let res = client.get(format!("{base}{route}")).send().await.unwrap();
        assert_eq!(res.status(), 200);
        assert!(res.headers()["content-type"].to_str().unwrap().contains("text/html"));
    }
    for missing in ["/api", "/api/nonexistent/route", "/assets/missing.css", "/static/missing.js", "/uploads/nested/missing.mp4"] {
        assert_eq!(
            client.get(format!("{base}{missing}")).send().await.unwrap().status(),
            404,
            "expected 404 on {missing}"
        );
    }

    let css = client.get(format!("{base}/assets/app.css")).send().await.unwrap();
    assert_eq!(css.status(), 200);
    assert!(css.headers()["content-type"].to_str().unwrap().contains("text/css"));

    handle.abort();
}

#[tokio::test]
async fn test_lan_privacy_guard_fail_closed_and_blocks_remote_workspace() {
    let dir = TempDir::new().unwrap();
    let state = AppState::new(dir.path().to_path_buf(), None, None).unwrap();
    let app = build_app(state);

    // Missing ConnectInfo fails closed (403)
    let bare_req = Request::builder().uri("/api/vault/list").body(Body::empty()).unwrap();
    assert_eq!(app.clone().oneshot(bare_req).await.unwrap().status(), StatusCode::FORBIDDEN);

    let remote_ip = ConnectInfo(SocketAddr::from(([192, 168, 1, 77], 55000)));
    for blocked in [
        "/api/vault/list",
        "/api/settings",
        "/api/convert/formats",
        "/api/pdf/inspect",
        "/api/fs/thumbnail?path=secret.png",
        "/api/fs/search?q=secret",
        "/api/fs/index/status",
        "/api/fs/list?path=C%3A%5Csecret.zip%3A%3A",
        "/api/fs/archive/extract",
        "/api/fs/quick-share",
        "/api/party/create",
        "/api/party/create/",
        "/api/party//create",
        "/api/party/%63reate",
        "/api/transfer/create",
        "/api/transfer/create/",
        "/api/transfer//create",
        "/api/transfer/abc/stop/",
    ] {
        let mut req = Request::builder()
            .uri(blocked)
            .header("host", "192.168.1.10:8000")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(remote_ip);
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "expected 403 on {blocked}");
    }

    // Host, Origin, null origin, and cross-site fetch metadata validation.
    for (host, origin, fetch_site) in [
        ("evil.example.com", None, None),
        ("192.168.1.10:8000", Some("http://evil.example.com"), None),
        ("192.168.1.10:8000", Some("null"), None),
        ("192.168.1.10:8000", None, Some("cross-site")),
    ] {
        let mut builder = Request::builder().uri("/health").header("host", host);
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        if let Some(site) = fetch_site {
            builder = builder.header("sec-fetch-site", site);
        }
        let mut req = builder.body(Body::empty()).unwrap();
        req.extensions_mut().insert(remote_ip);
        assert_eq!(
            app.clone().oneshot(req).await.unwrap().status(),
            StatusCode::FORBIDDEN,
            "host={host} origin={origin:?} site={fetch_site:?}"
        );
    }

    // Remote health returns sanitized minimal stream-only view (same-origin request accepted).
    let mut hreq = Request::builder()
        .uri("/api/health")
        .header("host", "192.168.1.10:8000")
        .header("origin", "http://192.168.1.10:8000")
        .body(Body::empty())
        .unwrap();
    hreq.extensions_mut().insert(remote_ip);
    let hresp = app.clone().oneshot(hreq).await.unwrap();
    assert_eq!(hresp.status(), StatusCode::OK);
    let body = hresp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["lan_locked"], true);
    assert_eq!(json["features"], json!(["stream"]));

    // Loopback clients may use loopback origins and still enforce Host/Origin validation.
    let loopback_ip = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 56000)));
    let mut local_ok = Request::builder()
        .uri("/api/health")
        .header("host", "127.0.0.1:8000")
        .header("origin", "http://127.0.0.1:8000")
        .body(Body::empty())
        .unwrap();
    local_ok.extensions_mut().insert(loopback_ip);
    assert_eq!(app.clone().oneshot(local_ok).await.unwrap().status(), StatusCode::OK);

    let mut local_bad_origin = Request::builder()
        .uri("/api/health")
        .header("host", "127.0.0.1:8000")
        .header("origin", "http://evil.example.com")
        .body(Body::empty())
        .unwrap();
    local_bad_origin.extensions_mut().insert(loopback_ip);
    assert_eq!(app.clone().oneshot(local_bad_origin).await.unwrap().status(), StatusCode::FORBIDDEN);

    let mut local_bad_host = Request::builder()
        .uri("/api/health")
        .header("host", "evil.example.com")
        .body(Body::empty())
        .unwrap();
    local_bad_host.extensions_mut().insert(loopback_ip);
    assert_eq!(app.clone().oneshot(local_bad_host).await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_fs_quick_share_stages_files_and_validates_inputs() {
    let (base, tmp, _events, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();
    let src = tmp.path().join("share-note.txt");
    std::fs::write(&src, b"quick-share-body").unwrap();
    let dir = tmp.path().join("share-dir");
    std::fs::create_dir(&dir).unwrap();
    let src_str = src.to_string_lossy().to_string();

    // Happy path: stages the file, opens a QR/PIN session with the file attached.
    let resp = client
        .post(format!("{base}/api/fs/quick-share"))
        .json(&json!({ "paths": [src_str] }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["staged"], json!(["share-note.txt"]));
    assert_eq!(body["files"][0]["name"], "share-note.txt");
    assert!(body["join_url"].as_str().unwrap().contains("/transfer/"));
    assert!(body["qr_svg"].as_str().unwrap().contains("<svg"));
    assert_eq!(body["pin"].as_str().unwrap().len(), 6);
    let sid = body["session_id"].as_str().unwrap().to_string();
    let token = body["session_token"].as_str().unwrap().to_string();
    let file_id = body["files"][0]["id"].as_str().unwrap().to_string();

    let dl = client
        .get(format!("{base}/api/transfer/{sid}/download/{file_id}?tk={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), 200);
    assert_eq!(dl.bytes().await.unwrap().as_ref(), b"quick-share-body");

    let stop = client
        .post(format!("{base}/api/transfer/{sid}/stop"))
        .send()
        .await
        .unwrap();
    assert_eq!(stop.status(), 200);

    // Validation parity: empty, relative, traversal, missing, directory, >25.
    for bad in [json!({ "paths": [] }), json!({ "paths": ["relative.txt"] })] {
        let r = client
            .post(format!("{base}/api/fs/quick-share"))
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400);
    }
    let traversal = format!("{}/../share-note.txt", tmp.path().join("share-dir").display());
    let r = client
        .post(format!("{base}/api/fs/quick-share"))
        .json(&json!({ "paths": [traversal] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let r = client
        .post(format!("{base}/api/fs/quick-share"))
        .json(&json!({ "paths": [tmp.path().join("missing.txt").to_string_lossy().to_string()] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let r = client
        .post(format!("{base}/api/fs/quick-share"))
        .json(&json!({ "paths": [dir.to_string_lossy().to_string()] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let many = vec![src.to_string_lossy().to_string(); 26];
    let r = client
        .post(format!("{base}/api/fs/quick-share"))
        .json(&json!({ "paths": many }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);

    handle.abort();
}
