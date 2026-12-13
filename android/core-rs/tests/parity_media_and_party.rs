//! Parity tests for Media CRUD, HTTP 206 Byte-Range streaming, Audio Tracks, Trim, Normal Cast, and Movie Party.
//! Expected RED (`501`) until Task 3 implements `media.rs`, `party.rs`, and `qr_svg.rs`.

mod common;

use serde_json::json;

#[tokio::test]
async fn test_media_upload_list_range206_rename_delete_parity() {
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

    let listed: serde_json::Value = client
        .get(format!("{base}/api/media/list"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(listed["video"].as_array().unwrap().iter().any(|x| x["name"] == "sample_clip.mp4"));

    // Full download advertises byte ranges
    let full = client.get(format!("{base}/uploads/sample_clip.mp4")).send().await.unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(full.headers()["accept-ranges"], "bytes");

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

    // Media trim missing-file graceful error JSON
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

    handle.abort();
}

#[tokio::test]
async fn test_normal_cast_and_movie_party_5min_qr_otp_sync_parity() {
    let (base, _tmp, hook_events, handle) = common::spawn_test_server().await;
    let host = reqwest::Client::builder().cookie_store(true).build().unwrap();
    let guest = reqwest::Client::builder().cookie_store(true).build().unwrap();

    // Seed demo.mp4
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

    // Normal wireless cast is auth-free + generates QR SVG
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

    let watch_meta: serde_json::Value = guest
        .get(format!("{base}/api/watch/demo.mp4"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(watch_meta["auth_required"], false);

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
    let pub_info: serde_json::Value = guest
        .get(format!("{base}/api/party/{pid}/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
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

    let stop = host
        .post(format!("{base}/api/party/{pid}/control"))
        .json(&json!({ "host_secret": host_secret, "action": "stop" }))
        .send()
        .await
        .unwrap();
    assert_eq!(stop.status(), 200);
    assert_eq!(stop.json::<serde_json::Value>().await.unwrap()["stopped"], true);

    // Projector WakeLock was activated then deactivated
    let evs = hook_events.lock().unwrap();
    assert!(evs.contains(&true) && *evs.last().unwrap() == false);

    handle.abort();
}
