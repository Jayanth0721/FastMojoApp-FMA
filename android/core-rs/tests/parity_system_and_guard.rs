//! Parity tests for System, Storage, Settings persistence, SPA/404 routing, and LAN Isolation Guard.

mod common;

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use fastmojo_core::config::AppSettings;
use fastmojo_core::server::build_app;
use fastmojo_core::system::AppState;
use http_body_util::BodyExt;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn test_health_storage_and_settings_persistence_parity() {
    let (base, tmp, hook_events, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    for path in ["/health", "/api/health"] {
        let resp = client.get(format!("{base}{path}")).send().await.unwrap();
        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], "3.2.3.1");
        assert_eq!(body["features"], json!(["media", "convert", "vault"]));
        assert!(body["capabilities"]["ffmpeg"].as_bool().unwrap());
        assert!(body["capabilities"]["pdf_editor"].as_bool().unwrap());
        assert!(body["capabilities"]["ocr"].as_bool().unwrap());
    }

    // Dynamic storage directory reconfiguration + creation
    let custom_root = tmp.path().join("custom_ws");
    let upd = client
        .post(format!("{base}/api/system/storage"))
        .json(&json!({
            "workspace_root": custom_root.to_string_lossy(),
            "uploads": custom_root.join("uploads").to_string_lossy(),
            "converted": custom_root.join("converted").to_string_lossy(),
            "vault": custom_root.join("vault").to_string_lossy(),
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

    // Traversal rejection on storage update
    let bad_storage = client
        .post(format!("{base}/api/system/storage"))
        .json(&json!({ "uploads": "../escape", "create_missing": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_storage.status(), 400);

    // Settings patch & reload verification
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
    let get_settings: AppSettings = client
        .get(format!("{base}/api/settings"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(get_settings.theme, "flux");
    assert_eq!(get_settings.media_language, "hin");
    assert_eq!(get_settings.app_rating, 5);
    assert!(!get_settings.vault_autosave);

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

    // SPA routes + API 404 + static asset parity
    for route in ["/", "/media", "/convert", "/vault", "/tutorial", "/settings"] {
        let res = client.get(format!("{base}{route}")).send().await.unwrap();
        assert_eq!(res.status(), 200);
        assert!(res.headers()["content-type"].to_str().unwrap().contains("text/html"));
    }
    assert_eq!(
        client.get(format!("{base}/api/nonexistent/route")).send().await.unwrap().status(),
        404
    );
    let css = client.get(format!("{base}/assets/app.css")).send().await.unwrap();
    assert_eq!(css.status(), 200);
    assert!(css.headers()["content-type"].to_str().unwrap().contains("text/css"));
    assert_eq!(
        client.get(format!("{base}/assets/missing.css")).send().await.unwrap().status(),
        404
    );

    handle.abort();
}

#[tokio::test]
async fn test_lan_privacy_guard_blocks_remote_workspace_access() {
    let dir = TempDir::new().unwrap();
    let state = AppState::new(dir.path().to_path_buf(), None, None).unwrap();
    let app = build_app(state);

    let remote_ip = ConnectInfo(SocketAddr::from(([192, 168, 1, 77], 55000)));
    for blocked in ["/api/vault/list", "/api/settings", "/api/convert/formats", "/api/pdf/inspect"] {
        let mut req = Request::builder().uri(blocked).body(Body::empty()).unwrap();
        req.extensions_mut().insert(remote_ip);
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "expected 403 on {blocked}");
    }

    // Remote health returns sanitized minimal stream-only view
    let mut hreq = Request::builder().uri("/api/health").body(Body::empty()).unwrap();
    hreq.extensions_mut().insert(remote_ip);
    let hresp = app.clone().oneshot(hreq).await.unwrap();
    assert_eq!(hresp.status(), StatusCode::OK);
    let body = hresp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["lan_locked"], true);
    assert_eq!(json["features"], json!(["stream"]));
}
