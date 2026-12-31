//! Parity tests for Media CRUD, HTTP 206 Byte-Range streaming, Audio Tracks, Trim, Normal Cast, and Movie Party.

mod common;

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use fastmojo_core::server::build_app;
use fastmojo_core::system::AppState;
use http_body_util::BodyExt;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn test_media_upload_list_tracks_range206_rename_delete_parity() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let payload = b"0123456789ABCDEF".repeat(8); // 128 bytes
    let part = reqwest::multipart::Part::bytes(payload.clone())
        .file_name("sample_clip.mp4")
        .mime_str("video/mp4")
        .unwrap();
    let form = reqwest::multipart::Form::new().part("files", part);

    let up = client
        .post(format!("{base}/api/media/upload"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(up.status(), 200);
    let up_json: serde_json::Value = up.json().await.unwrap();
    assert_eq!(up_json["files"][0]["filename"], "sample_clip.mp4");

    let listed_resp = client.get(format!("{base}/api/media/list")).send().await.unwrap();
    assert_eq!(listed_resp.status(), 200);
    let listed: serde_json::Value = listed_resp.json().await.unwrap();
    assert!(listed["video"].as_array().unwrap().iter().any(|x| x["name"] == "sample_clip.mp4"));

    // Audio tracks metadata endpoint parity
    let tracks_resp = client
        .get(format!("{base}/api/media/tracks/sample_clip.mp4"))
        .send()
        .await
        .unwrap();
    assert_eq!(tracks_resp.status(), 200);
    let tracks_json: serde_json::Value = tracks_resp.json().await.unwrap();
    assert_eq!(tracks_json["filename"], "sample_clip.mp4");
    assert!(tracks_json["tracks"].is_array());

    // Full download advertises byte ranges
    let full = client.get(format!("{base}/uploads/sample_clip.mp4")).send().await.unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(full.headers()["accept-ranges"], "bytes");
    assert_eq!(client.get(format!("{base}/uploads/missing.mp4")).send().await.unwrap().status(), 404);

    // Partial HTTP 206 byte range parity
    let partial = client
        .get(format!("{base}/uploads/sample_clip.mp4"))
        .header("Range", "bytes=16-31")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), 206);
    assert_eq!(partial.headers()["content-range"], "bytes 16-31/128");
    assert_eq!(partial.bytes().await.unwrap().as_ref(), &payload[16..32]);

    // Rename & Delete
    let ren = client
        .post(format!("{base}/api/media/rename/sample_clip.mp4"))
        .form(&[("new_name", "renamed_clip.mp4")])
        .send()
        .await
        .unwrap();
    assert_eq!(ren.status(), 200);

    let del = client
        .delete(format!("{base}/api/media/delete/renamed_clip.mp4"))
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), 200);

    // Media trim missing-file graceful error JSON (both urlencoded & multipart forms)
    let trim_missing = client
        .post(format!("{base}/api/media/trim"))
        .form(&[
            ("filename", "missing.mp4"),
            ("source_area", "uploads"),
            ("start_sec", "0"),
            ("end_sec", "2"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(trim_missing.status(), 200);
    assert_eq!(trim_missing.json::<serde_json::Value>().await.unwrap()["success"], false);

    let trim_mp = reqwest::multipart::Form::new()
        .text("filename", "missing.mp4")
        .text("source_area", "uploads")
        .text("start_sec", "0")
        .text("end_sec", "2")
        .text("output_name", "");
    let trim_mp_resp = client
        .post(format!("{base}/api/media/trim"))
        .multipart(trim_mp)
        .send()
        .await
        .unwrap();
    assert_eq!(trim_mp_resp.status(), 200);
    assert_eq!(trim_mp_resp.json::<serde_json::Value>().await.unwrap()["success"], false);

    handle.abort();
}

#[tokio::test]
async fn test_normal_cast_and_movie_party_5min_qr_otp_state_sse_sync_parity() {
    let (base, _tmp, hook_events, handle) = common::spawn_test_server().await;
    let host = reqwest::Client::builder().cookie_store(true).build().unwrap();
    let guest = reqwest::Client::builder().cookie_store(true).build().unwrap();

    let part = reqwest::multipart::Part::bytes(b"FTYPMP4DATA_".repeat(64))
        .file_name("demo.mp4")
        .mime_str("video/mp4")
        .unwrap();
    let up = host
        .post(format!("{base}/api/media/upload"))
        .multipart(reqwest::multipart::Form::new().part("files", part))
        .send()
        .await
        .unwrap();
    assert_eq!(up.status(), 200);

    // Normal wireless cast enable / meta / disable
    let cast = host
        .post(format!("{base}/api/stream/normal/enable"))
        .json(&json!({ "filename": "demo.mp4" }))
        .send()
        .await
        .unwrap();
    assert_eq!(cast.status(), 200);
    let cast_json: serde_json::Value = cast.json().await.unwrap();
    assert!(cast_json["watch_url"].as_str().unwrap().contains("/watch/demo.mp4"));
    assert!(cast_json["qr_svg"].as_str().unwrap().contains("<svg"));

    let watch_resp = guest.get(format!("{base}/api/watch/demo.mp4")).send().await.unwrap();
    assert_eq!(watch_resp.status(), 200);
    assert_eq!(watch_resp.json::<serde_json::Value>().await.unwrap()["auth_required"], false);

    let dis = host
        .post(format!("{base}/api/stream/normal/disable"))
        .json(&json!({ "filename": "demo.mp4" }))
        .send()
        .await
        .unwrap();
    assert_eq!(dis.status(), 200);

    // Movie Party with 5-minute OTP & Projector WakeLock enabled
    let created = host
        .post(format!("{base}/api/party/create"))
        .json(&json!({
            "filename": "demo.mp4",
            "auth_mode": "otp",
            "position_sec": 360.0,
            "is_playing": true,
            "duration_sec": 1200.0,
            "projector_mode": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let p: serde_json::Value = created.json().await.unwrap();
    let pid = p["party_id"].as_str().unwrap().to_string();
    let otp = p["otp"].as_str().unwrap().to_string();
    let host_secret = p["host_secret"].as_str().unwrap().to_string();
    assert_eq!(otp.len(), 6);
    assert!(otp.chars().all(|c| c.is_ascii_digit()));
    assert_eq!(p["expires_in_sec"], 300);
    assert!(p["qr_svg"].as_str().unwrap().contains("<svg"));

    // Public info must never leak secrets
    let pub_resp = guest.get(format!("{base}/api/party/{pid}/info")).send().await.unwrap();
    assert_eq!(pub_resp.status(), 200);
    let pub_info: serde_json::Value = pub_resp.json().await.unwrap();
    assert!(pub_info.get("otp").is_none());
    assert!(pub_info.get("qr_token").is_none());
    assert!(pub_info.get("host_secret").is_none());
    assert_eq!(pub_info["join_open"], true);

    // Bad OTP rejected with 401
    let bad_otp = if otp == "999999" { "000000" } else { "999999" };
    let reject = guest
        .post(format!("{base}/api/party/{pid}/join"))
        .json(&json!({ "otp": bad_otp }))
        .send()
        .await
        .unwrap();
    assert_eq!(reject.status(), 401);

    // Valid OTP succeeds & sets viewer token
    let joined = guest
        .post(format!("{base}/api/party/{pid}/join"))
        .json(&json!({ "otp": otp }))
        .send()
        .await
        .unwrap();
    assert_eq!(joined.status(), 200);
    let viewer_tok = joined.json::<serde_json::Value>().await.unwrap()["viewer_token"]
        .as_str()
        .unwrap()
        .to_string();

    // Party state & SSE event stream parity
    let state_resp = guest
        .get(format!("{base}/api/party/{pid}/state"))
        .header("X-Party-Token", &viewer_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(state_resp.status(), 200);
    assert!(state_resp.json::<serde_json::Value>().await.unwrap()["position_sec"].as_f64().unwrap() >= 360.0);

    let mut party_sse = guest
        .get(format!("{base}/api/party/{pid}/events"))
        .header("X-Party-Token", &viewer_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(party_sse.status(), 200);
    assert!(party_sse.headers()["content-type"].to_str().unwrap().contains("text/event-stream"));
    let sse_connected = party_sse.chunk().await.unwrap().unwrap();
    let sse_connected_txt = String::from_utf8_lossy(&sse_connected);
    assert!(sse_connected_txt.contains("event: connected") && sse_connected_txt.contains(&pid));

    // Guest cannot hijack host controls (403)
    let hijack = guest
        .post(format!("{base}/api/party/{pid}/control"))
        .json(&json!({ "host_secret": viewer_tok, "action": "pause", "position_sec": 10.0 }))
        .send()
        .await
        .unwrap();
    assert_eq!(hijack.status(), 403);

    // Host seek & pause succeeds, Stop Streaming releases Projector WakeLock
    let seek = host
        .post(format!("{base}/api/party/{pid}/control"))
        .json(&json!({ "host_secret": host_secret, "action": "pause", "position_sec": 500.0 }))
        .send()
        .await
        .unwrap();
    assert_eq!(seek.status(), 200);
    assert_eq!(seek.json::<serde_json::Value>().await.unwrap()["is_playing"], false);
    let sse_update = party_sse.chunk().await.unwrap().unwrap();
    let sse_update_txt = String::from_utf8_lossy(&sse_update);
    assert!(sse_update_txt.contains("event: update") && sse_update_txt.contains("500.0"));

    let stop = host
        .post(format!("{base}/api/party/{pid}/control"))
        .json(&json!({ "host_secret": host_secret, "action": "stop" }))
        .send()
        .await
        .unwrap();
    assert_eq!(stop.status(), 200);
    assert_eq!(stop.json::<serde_json::Value>().await.unwrap()["stopped"], true);

    let evs = hook_events.lock().unwrap();
    assert!(evs.contains(&true) && !*evs.last().unwrap());

    handle.abort();
}

#[tokio::test]
async fn test_movie_party_300s_expiry_returns_410_for_new_guest_and_200_for_joined_guest() {
    let dir = TempDir::new().unwrap();
    let state = AppState::new(dir.path().to_path_buf(), None, None).unwrap();
    std::fs::write(dir.path().join("uploads").join("film.mp4"), b"MP4_300S_TEST_DATA").unwrap();
    let app = build_app(state.clone());
    let local_ip = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 41000)));

    let mut create_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/party/create")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "filename": "film.mp4",
                "auth_mode": "otp",
                "position_sec": 100.0,
                "is_playing": true
            })
            .to_string(),
        ))
        .unwrap();
    create_req.extensions_mut().insert(local_ip);
    let create_resp = app.clone().oneshot(create_req).await.unwrap();
    assert_eq!(create_resp.status(), StatusCode::OK);
    let create_bytes = create_resp.into_body().collect().await.unwrap().to_bytes();
    let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
    let pid = created["party_id"].as_str().unwrap();
    let otp = created["otp"].as_str().unwrap();
    let qr_token = created["qr_token"].as_str().unwrap();

    // Guest 1 joins inside 300s window and receives fastmojo_party_token cookie
    let mut join1_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri(format!("/api/party/{pid}/join"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "otp": otp }).to_string()))
        .unwrap();
    join1_req.extensions_mut().insert(local_ip);
    let join1_resp = app.clone().oneshot(join1_req).await.unwrap();
    assert_eq!(join1_resp.status(), StatusCode::OK);
    let set_cookie = join1_resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(set_cookie.contains("fastmojo_party_token="));
    assert!(set_cookie.contains("HttpOnly"));
    let join1_bytes = join1_resp.into_body().collect().await.unwrap().to_bytes();
    let join1_json: serde_json::Value = serde_json::from_slice(&join1_bytes).unwrap();
    let guest1_tok = join1_json["viewer_token"].as_str().unwrap().to_string();

    // Advance party clock past the 300-second join TTL
    state.inner.parties.advance_clock_secs(301.0);

    // New guest 2 cannot join after 300s even with valid OTP or QR token -> 410 Gone
    let mut late_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri(format!("/api/party/{pid}/join"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "qr_token": qr_token }).to_string()))
        .unwrap();
    late_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(late_req).await.unwrap().status(), StatusCode::GONE);

    // Existing joined Guest 1 keeps watching -> 200 OK on state & reconnect
    let mut state_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("GET")
        .uri(format!("/api/party/{pid}/state"))
        .header("X-Party-Token", &guest1_tok)
        .body(Body::empty())
        .unwrap();
    state_req.extensions_mut().insert(local_ip);
    let state_resp = app.clone().oneshot(state_req).await.unwrap();
    assert_eq!(state_resp.status(), StatusCode::OK);

    let mut reconnect_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri(format!("/api/party/{pid}/join"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, format!("fastmojo_party_token={guest1_tok}"))
        .body(Body::from("{}"))
        .unwrap();
    reconnect_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(reconnect_req).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn test_non_loopback_uploads_403_isolation_and_range_edge_cases() {
    let dir = TempDir::new().unwrap();
    let state = AppState::new(dir.path().to_path_buf(), None, None).unwrap();
    let media_bytes = b"0123456789ABCDEF".repeat(8); // 128 bytes
    std::fs::write(dir.path().join("uploads").join("private.mp4"), &media_bytes).unwrap();
    std::fs::write(dir.path().join("uploads").join("other.mp4"), b"OTHER_FILE").unwrap();

    let app = build_app(state);
    let local_ip = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 42000)));
    let remote_ip = ConnectInfo(SocketAddr::from(([192, 168, 1, 88], 55100)));

    // 1. Non-loopback client cannot read /uploads/* or /api/watch/* or create parties when lan_full_access=false
    let mut unauth_media = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/uploads/private.mp4").body(Body::empty()).unwrap();
    unauth_media.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(unauth_media).await.unwrap().status(), StatusCode::FORBIDDEN);

    let mut unauth_watch = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/api/watch/private.mp4").body(Body::empty()).unwrap();
    unauth_watch.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(unauth_watch).await.unwrap().status(), StatusCode::FORBIDDEN);

    // Unshared non-existent path must return 403 (not 404) so remote probes cannot enumerate uploads
    let mut oracle_watch = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .uri("/api/watch/does_not_exist.mp4")
        .body(Body::empty())
        .unwrap();
    oracle_watch.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(oracle_watch).await.unwrap().status(), StatusCode::FORBIDDEN);

    let mut remote_create = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .method("POST")
        .uri("/api/party/create")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "filename": "private.mp4" }).to_string()))
        .unwrap();
    remote_create.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(remote_create).await.unwrap().status(), StatusCode::FORBIDDEN);

    // 2. Host enables Normal Cast -> remote peer can stream /uploads/private.mp4 + Range 206 (including suffix/open-end/HEAD/416)
    let mut en_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/stream/normal/enable")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "filename": "private.mp4" }).to_string()))
        .unwrap();
    en_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(en_req).await.unwrap().status(), StatusCode::OK);

    let mut head_req = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .method("HEAD")
        .uri("/uploads/private.mp4")
        .body(Body::empty())
        .unwrap();
    head_req.extensions_mut().insert(remote_ip);
    let head_resp = app.clone().oneshot(head_req).await.unwrap();
    assert_eq!(head_resp.status(), StatusCode::OK);
    assert_eq!(head_resp.headers()[header::ACCEPT_RANGES], "bytes");
    assert_eq!(head_resp.headers()[header::CONTENT_LENGTH], "128");

    let mut suffix_req = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .uri("/uploads/private.mp4")
        .header(header::RANGE, "bytes=-16")
        .body(Body::empty())
        .unwrap();
    suffix_req.extensions_mut().insert(remote_ip);
    let suffix_resp = app.clone().oneshot(suffix_req).await.unwrap();
    assert_eq!(suffix_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(suffix_resp.headers()[header::CONTENT_RANGE], "bytes 112-127/128");
    assert_eq!(suffix_resp.into_body().collect().await.unwrap().to_bytes().as_ref(), &media_bytes[112..128]);

    let mut bad_range_req = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .uri("/uploads/private.mp4")
        .header(header::RANGE, "bytes=9999-")
        .body(Body::empty())
        .unwrap();
    bad_range_req.extensions_mut().insert(remote_ip);
    let bad_range_resp = app.clone().oneshot(bad_range_req).await.unwrap();
    assert_eq!(bad_range_resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(bad_range_resp.headers()[header::CONTENT_RANGE], "bytes */128");

    // Other unshared file remains 403
    let mut other_req = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/uploads/other.mp4").body(Body::empty()).unwrap();
    other_req.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(other_req).await.unwrap().status(), StatusCode::FORBIDDEN);

    // 3. Disable Normal Cast -> remote access returns 403 again
    let mut dis_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/stream/normal/disable")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "filename": "private.mp4" }).to_string()))
        .unwrap();
    dis_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(dis_req).await.unwrap().status(), StatusCode::OK);

    let mut blocked_again = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/uploads/private.mp4").body(Body::empty()).unwrap();
    blocked_again.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(blocked_again).await.unwrap().status(), StatusCode::FORBIDDEN);

    // 4. Movie Party viewer cookie grants /uploads/private.mp4 until host stops party
    let mut pc_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/party/create")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "filename": "private.mp4", "auth_mode": "qr" }).to_string()))
        .unwrap();
    pc_req.extensions_mut().insert(local_ip);
    let pc_body = app.clone().oneshot(pc_req).await.unwrap().into_body().collect().await.unwrap().to_bytes();
    let party: serde_json::Value = serde_json::from_slice(&pc_body).unwrap();
    let pid = party["party_id"].as_str().unwrap();
    let qr_tok = party["qr_token"].as_str().unwrap();
    let hsec = party["host_secret"].as_str().unwrap();

    let mut join_req = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .method("POST")
        .uri(format!("/api/party/{pid}/join"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "qr_token": qr_tok }).to_string()))
        .unwrap();
    join_req.extensions_mut().insert(remote_ip);
    let join_body = app.clone().oneshot(join_req).await.unwrap().into_body().collect().await.unwrap().to_bytes();
    let vtok = serde_json::from_slice::<serde_json::Value>(&join_body).unwrap()["viewer_token"]
        .as_str()
        .unwrap()
        .to_string();

    let mut party_stream = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .uri(format!("/uploads/private.mp4?party={pid}"))
        .header(header::COOKIE, format!("fastmojo_party_token={vtok}"))
        .header(header::RANGE, "bytes=100-")
        .body(Body::empty())
        .unwrap();
    party_stream.extensions_mut().insert(remote_ip);
    let party_stream_resp = app.clone().oneshot(party_stream).await.unwrap();
    assert_eq!(party_stream_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(party_stream_resp.into_body().collect().await.unwrap().to_bytes().as_ref(), &media_bytes[100..128]);

    // Host stops party -> remote stream access immediately returns 403
    let mut stop_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri(format!("/api/party/{pid}/control"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "host_secret": hsec, "action": "stop" }).to_string()))
        .unwrap();
    stop_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(stop_req).await.unwrap().status(), StatusCode::OK);

    let mut post_stop_stream = Request::builder().header(header::HOST, "192.168.1.10:8000")
        .uri(format!("/uploads/private.mp4?party={pid}"))
        .header(header::COOKIE, format!("fastmojo_party_token={vtok}"))
        .body(Body::empty())
        .unwrap();
    post_stop_stream.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(post_stop_stream).await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_rename_revokes_normal_lan_stream_exposure_and_rejects_bad_trim_numbers() {
    let dir = TempDir::new().unwrap();
    let state = AppState::new(dir.path().to_path_buf(), None, None).unwrap();
    std::fs::write(dir.path().join("uploads").join("old.mp4"), b"SHARED_DATA").unwrap();

    let app = build_app(state);
    let local_ip = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 43000)));
    let remote_ip = ConnectInfo(SocketAddr::from(([192, 168, 1, 77], 55200)));

    // Enable zero-auth Normal Cast for old.mp4
    let mut en_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/stream/normal/enable")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "filename": "old.mp4" }).to_string()))
        .unwrap();
    en_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(en_req).await.unwrap().status(), StatusCode::OK);

    // Confirm remote peer can access old.mp4 before rename
    let mut before_watch = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/api/watch/old.mp4").body(Body::empty()).unwrap();
    before_watch.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(before_watch).await.unwrap().status(), StatusCode::OK);

    // Rename old.mp4 -> new.mp4, then place a brand new private file at old.mp4
    let mut ren_req = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/media/rename/old.mp4")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("new_name=new.mp4"))
        .unwrap();
    ren_req.extensions_mut().insert(local_ip);
    assert_eq!(app.clone().oneshot(ren_req).await.unwrap().status(), StatusCode::OK);

    std::fs::write(dir.path().join("uploads").join("old.mp4"), b"NEW_PRIVATE_DATA").unwrap();

    // Re-uploaded private file under old name must NOT leak unauthenticated to LAN clients
    let mut after_upload = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/uploads/old.mp4").body(Body::empty()).unwrap();
    after_upload.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(after_upload).await.unwrap().status(), StatusCode::FORBIDDEN);

    let mut after_watch = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/api/watch/old.mp4").body(Body::empty()).unwrap();
    after_watch.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(after_watch).await.unwrap().status(), StatusCode::FORBIDDEN);

    // Renamed destination must remain unshared unless explicitly re-enabled
    let mut new_watch = Request::builder().header(header::HOST, "192.168.1.10:8000").uri("/api/watch/new.mp4").body(Body::empty()).unwrap();
    new_watch.extensions_mut().insert(remote_ip);
    assert_eq!(app.clone().oneshot(new_watch).await.unwrap().status(), StatusCode::FORBIDDEN);

    // Unparseable trim numeric fields must fail explicitly instead of defaulting to 0..10s
    let mut bad_trim = Request::builder().header(header::HOST, "127.0.0.1:8000")
        .method("POST")
        .uri("/api/media/trim")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("filename=new.mp4&start_sec=abc&end_sec=5"))
        .unwrap();
    bad_trim.extensions_mut().insert(local_ip);
    let bad_trim_body = app.clone().oneshot(bad_trim).await.unwrap().into_body().collect().await.unwrap().to_bytes();
    let bad_trim_json: serde_json::Value = serde_json::from_slice(&bad_trim_body).unwrap();
    assert_eq!(bad_trim_json["success"], false);
    assert!(bad_trim_json["error"].as_str().unwrap().contains("start_sec"));
}
