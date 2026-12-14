//! Parity tests for Knowledge Vault (.md/.txt), Snapshots, Keep notes, Tags, Daily, Templates, Export/ENEX Import, Backup & Cloud WebDAV.

mod common;

use std::io::Cursor;

use serde_json::json;

#[tokio::test]
async fn test_vault_full_crud_snapshots_keep_extras_enex_and_backup_parity() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Create folder + .md note + .txt note (must preserve .txt extension)
    assert_eq!(
        client
            .post(format!("{base}/api/vault/create"))
            .form(&[("path", "projects"), ("type", "folder")])
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .post(format!("{base}/api/vault/create"))
            .form(&[("path", "projects/sample.md"), ("content", "# Hello\n[[welcome]]"), ("type", "file")])
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let txt = client
        .post(format!("{base}/api/vault/create"))
        .form(&[("path", "projects/roadmap.txt"), ("content", "Plain text\nLine 2"), ("type", "file")])
        .send()
        .await
        .unwrap();
    assert_eq!(txt.status(), 200);
    assert_eq!(txt.json::<serde_json::Value>().await.unwrap()["path"], "projects/roadmap.txt");

    // List tree
    let tree_resp = client.get(format!("{base}/api/vault/list")).send().await.unwrap();
    assert_eq!(tree_resp.status(), 200);
    let tree: Vec<serde_json::Value> = tree_resp.json().await.unwrap();
    assert!(!tree.is_empty());

    // Write creates snapshot, search finds updated content, snapshot restore recovers original
    assert_eq!(
        client
            .post(format!("{base}/api/vault/write"))
            .form(&[("path", "projects/sample.md"), ("content", "# Updated\nBody")])
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let hits: serde_json::Value = client
        .get(format!("{base}/api/vault/search"))
        .query(&[("q", "Updated")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(hits["results"].as_array().unwrap().iter().any(|r| r["path"] == "projects/sample.md"));

    let snaps: serde_json::Value = client
        .get(format!("{base}/api/vault/snapshots"))
        .query(&[("path", "projects/sample.md")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let snap_id = snaps["snapshots"][0]["id"].as_str().unwrap();
    let restored: serde_json::Value = client
        .post(format!("{base}/api/vault/snapshots/restore"))
        .form(&[("path", "projects/sample.md"), ("snapId", snap_id)])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(restored["content"].as_str().unwrap().contains("[[welcome]]"));

    // Rename & Delete parity
    let ren = client
        .post(format!("{base}/api/vault/rename"))
        .form(&[("oldPath", "projects/roadmap.txt"), ("newPath", "projects/roadmap_v2.txt")])
        .send()
        .await
        .unwrap();
    assert_eq!(ren.status(), 200);
    let del = client
        .post(format!("{base}/api/vault/delete"))
        .form(&[("path", "projects/roadmap_v2.txt")])
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), 200);

    // Keep quick notes persistence
    let keep_save = client
        .post(format!("{base}/api/vault/keep"))
        .json(&json!([{ "id": "k1", "title": "Groceries", "body": "Coffee", "color": "amber", "pinned": true, "updated_at": "2026-12-13" }]))
        .send()
        .await
        .unwrap();
    assert_eq!(keep_save.status(), 200);
    let keep_list: Vec<serde_json::Value> = client
        .get(format!("{base}/api/vault/keep"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(keep_list.len(), 1);
    assert_eq!(keep_list[0]["title"], "Groceries");

    // Traversal guard
    let trav = client
        .get(format!("{base}/api/vault/read"))
        .query(&[("path", "../settings.json")])
        .send()
        .await
        .unwrap();
    assert_eq!(trav.status(), 400);

    // Daily note idempotency + templates list/apply + tags + ENEX import + HTML/PDF export + offline AI + ZIP backup
    let d1: serde_json::Value = client
        .post(format!("{base}/api/vault/daily"))
        .form(&[("date", "2026-12-13")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d1["created"], true);
    let d2: serde_json::Value = client
        .post(format!("{base}/api/vault/daily"))
        .form(&[("date", "2026-12-13")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d2["created"], false);

    let tpls: serde_json::Value = client
        .get(format!("{base}/api/vault/templates"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(tpls["templates"].as_array().unwrap().len() >= 4);

    let tpl_app: serde_json::Value = client
        .post(format!("{base}/api/vault/templates/apply"))
        .form(&[("templateId", "meeting"), ("title", "Weekly Sync"), ("path", "Meetings/sync.md")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(tpl_app["content"].as_str().unwrap().contains("Weekly Sync"));

    let tags: serde_json::Value = client
        .get(format!("{base}/api/vault/tags"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tag_names: Vec<&str> = tags["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["tag"].as_str().unwrap())
        .collect();
    assert!(tag_names.contains(&"daily") && tag_names.contains(&"meeting"));

    // Evernote .enex import
    let enex = br#"<?xml version="1.0" encoding="UTF-8"?><en-export><note><title>Imported Idea</title><tag>idea</tag><content><![CDATA[<en-note><div>Hello Evernote</div></en-note>]]></content></note></en-export>"#.to_vec();
    let imp_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(enex).file_name("notes.enex"))
        .text("folder", "Imported");
    let imp: serde_json::Value = client
        .post(format!("{base}/api/vault/import"))
        .multipart(imp_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(imp["count"], 1);

    let html_exp = client
        .get(format!("{base}/api/vault/export"))
        .query(&[("path", "Meetings/sync.md"), ("format", "html")])
        .send()
        .await
        .unwrap();
    assert_eq!(html_exp.status(), 200);
    assert!(String::from_utf8_lossy(&html_exp.bytes().await.unwrap()).contains("Weekly Sync"));

    let pdf_exp = client
        .get(format!("{base}/api/vault/export"))
        .query(&[("path", "Meetings/sync.md"), ("format", "pdf")])
        .send()
        .await
        .unwrap();
    assert_eq!(pdf_exp.status(), 200);
    assert!(pdf_exp.bytes().await.unwrap().starts_with(b"%PDF"));

    // Offline AI fallback returns structured response even with no Ollama running
    let ai: serde_json::Value = client
        .post(format!("{base}/api/vault/ai/ask"))
        .form(&[("prompt", "Summarize Weekly Sync"), ("notePath", "Meetings/sync.md")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ai.get("answer").is_some());

    // Backup export ZIP archive validity check
    let bak = client.get(format!("{base}/api/backup/export")).send().await.unwrap();
    assert_eq!(bak.status(), 200);
    let bak_bytes = bak.bytes().await.unwrap();
    let archive = zip::ZipArchive::new(Cursor::new(bak_bytes)).expect("valid backup zip");
    assert!(!archive.is_empty());

    handle.abort();
}

#[tokio::test]
async fn test_cloud_configs_test_browse_and_import_parity() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let cfgs_resp = client.get(format!("{base}/api/cloud/configs")).send().await.unwrap();
    assert_eq!(cfgs_resp.status(), 200);
    let cfgs: serde_json::Value = cfgs_resp.json().await.unwrap();
    assert!(cfgs["configs"].as_array().unwrap().iter().any(|c| c["provider"] == "casaos_nas"));

    let saved = client
        .post(format!("{base}/api/cloud/configs/casaos_nas"))
        .json(&json!({
            "url": "http://127.0.0.1:9999/dav",
            "username": "jayanth",
            "password": "super-secret-password",
            "enabled": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), 200);
    let saved_json: serde_json::Value = saved.json().await.unwrap();
    assert_ne!(saved_json["config"]["password_masked"], "super-secret-password");

    // Unreachable configured WebDAV surfaces structured errors cleanly (no fake movies / placeholder file)
    let test_conn = client.post(format!("{base}/api/cloud/test/casaos_nas")).send().await.unwrap();
    assert_eq!(test_conn.status(), 200);
    let test_json: serde_json::Value = test_conn.json().await.unwrap();
    assert_eq!(test_json["ok"], false);

    let browse = client.get(format!("{base}/api/cloud/browse/casaos_nas")).send().await.unwrap();
    assert_eq!(browse.status(), 200);
    let browse_json: serde_json::Value = browse.json().await.unwrap();
    assert_eq!(browse_json["files"].as_array().unwrap().len(), 0);
    assert!(browse_json["error"].as_str().is_some());

    let imp = client
        .post(format!("{base}/api/cloud/import"))
        .json(&json!({ "provider": "casaos_nas", "remote_path": "/Movies/SampleMovie.mp4" }))
        .send()
        .await
        .unwrap();
    assert_eq!(imp.status(), 200);
    let imp_json: serde_json::Value = imp.json().await.unwrap();
    assert_eq!(imp_json["success"], false);
    assert!(!tmp.path().join("uploads").join("SampleMovie.mp4").exists());

    handle.abort();
}

#[tokio::test]
async fn test_cloud_webdav_mock_propfind_browse_and_import_bytes() {
    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::{header, StatusCode};
    use axum::response::Response;
    use axum::Router;

    let expected_payload = b"REAL-WEBDAV-BINARY-STREAM-0123456789".to_vec();
    let payload_for_srv = expected_payload.clone();

    // Ephemeral local mock WebDAV server supporting Basic-Auth PROPFIND (Depth 0/1) and GET.
    let mock_app = Router::new().fallback(move |req: Request| {
        let payload = payload_for_srv.clone();
        async move {
            let auth = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            // Base64("nasuser:naspass") == "bmFzdXNlcjpuYXNwYXNz"
            if auth != "Basic bmFzdXNlcjpuYXNwYXNz" {
                return Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .body(Body::from("Unauthorized"))
                    .unwrap();
            }

            let method = req.method().as_str();
            let path = req.uri().path();
            if method == "PROPFIND" {
                let depth = req
                    .headers()
                    .get("Depth")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("0");
                let xml = if depth == "0" {
                    r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/dav/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response></D:multistatus>"#
                } else {
                    r#"<?xml version="1.0" encoding="utf-8"?>
                    <D:multistatus xmlns:D="DAV:">
                      <D:response><D:href>/dav/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>
                      <D:response><D:href>/dav/Movies/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>
                      <D:response><D:href>/dav/Test%20Clip.mp4</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>36</D:getcontentlength><D:getlastmodified>Mon, 14 Dec 2026 06:00:00 GMT</D:getlastmodified></D:prop></D:propstat></D:response>
                    </D:multistatus>"#
                };
                return Response::builder()
                    .status(StatusCode::MULTI_STATUS)
                    .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
                    .body(Body::from(xml))
                    .unwrap();
            }
            if method == "GET" && path == "/dav/Test%20Clip.mp4" {
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "video/mp4")
                    .body(Body::from(payload))
                    .unwrap();
            }
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::from("Not found"))
                .unwrap()
        }
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let mock_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Configure provider pointing at mock WebDAV server
    let saved: serde_json::Value = client
        .post(format!("{base}/api/cloud/configs/webdav"))
        .json(&json!({
            "url": format!("http://{mock_addr}/dav"),
            "username": "nasuser",
            "password": "naspass",
            "enabled": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["config"]["password_masked"], "****");

    // Empty/masked password update must keep the stored credential intact
    let patched = client
        .post(format!("{base}/api/cloud/configs/webdav"))
        .json(&json!({ "password": "****", "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(patched.status(), 200);

    // Real PROPFIND Depth: 0 test succeeds
    let test_res: serde_json::Value = client
        .post(format!("{base}/api/cloud/test/webdav"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(test_res["ok"], true);

    // Real PROPFIND Depth: 1 browse parses folder + percent-decoded file
    let browse_res: serde_json::Value = client
        .get(format!("{base}/api/cloud/browse/webdav"))
        .query(&[("path", "/")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let files = browse_res["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["name"], "Movies");
    assert_eq!(files[0]["is_dir"], true);
    assert_eq!(files[1]["name"], "Test Clip.mp4");
    assert_eq!(files[1]["size"], expected_payload.len() as u64);

    // Real GET import writes exact bytes into uploads/
    let imp_res: serde_json::Value = client
        .post(format!("{base}/api/cloud/import"))
        .json(&json!({ "provider": "webdav", "remote_path": "/Test Clip.mp4" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(imp_res["success"], true);
    assert_eq!(imp_res["size"], expected_payload.len() as u64);
    let saved_bytes = std::fs::read(tmp.path().join("uploads").join("Test Clip.mp4")).unwrap();
    assert_eq!(saved_bytes, expected_payload);

    // Traversal attack rejected cleanly
    let bad_imp = client
        .post(format!("{base}/api/cloud/import"))
        .json(&json!({ "provider": "webdav", "remote_path": "../../evil.mp4" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_imp.status(), 400);

    // Missing remote file returns structured failure instead of faking success
    let missing_imp: serde_json::Value = client
        .post(format!("{base}/api/cloud/import"))
        .json(&json!({ "provider": "webdav", "remote_path": "/does_not_exist.mp4" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(missing_imp["success"], false);

    mock_handle.abort();
    handle.abort();
}

#[tokio::test]
async fn test_vault_multipart_create_and_backup_excludes_cloud_passwords() {
    use std::io::Read;

    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Multipart form matches Dioxus frontend client.rs
    let form = reqwest::multipart::Form::new()
        .text("path", "multi/note.md")
        .text("content", "# Multipart\nWorks #frontend")
        .text("type", "file");
    let create = client
        .post(format!("{base}/api/vault/create"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(create.status(), 200);

    let read_res: serde_json::Value = client
        .get(format!("{base}/api/vault/read"))
        .query(&[("path", "multi/note.md")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(read_res["content"].as_str().unwrap().contains("# Multipart"));

    // Store a cloud password and verify backup ZIP does not pack raw cloud_configs.json
    client
        .post(format!("{base}/api/cloud/configs/casaos_nas"))
        .json(&json!({ "password": "top-secret-nas-pw" }))
        .send()
        .await
        .unwrap();
    client
        .post(format!("{base}/api/vault/keep"))
        .json(&json!([{ "id": "k9", "title": "KeepBackup", "body": "Saved", "color": "default", "pinned": false, "updated_at": "2026-12-14" }]))
        .send()
        .await
        .unwrap();

    let bak_bytes = client
        .get(format!("{base}/api/backup/export"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(bak_bytes)).unwrap();
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).unwrap();
        let name = f.name().to_string();
        if name == "keep_notes.json" {
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            assert!(s.contains("KeepBackup"));
        }
        names.push(name);
    }
    assert!(names.iter().any(|n| n == "vault/multi/note.md"));
    assert!(names.iter().any(|n| n == "keep_notes.json"));
    assert!(!names.iter().any(|n| n == "cloud_configs.json"));

    // Verify no temp backup archive leaks in config_home or OS temp_dir after download finishes
    let leftover_cfg: Vec<_> = std::fs::read_dir(_tmp.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("fastmojo_backup_"))
        .collect();
    assert!(leftover_cfg.is_empty());
    let leftover_tmp: Vec<_> = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("fastmojo_backup_{}_", std::process::id()))
        })
        .collect();
    assert!(leftover_tmp.is_empty());

    handle.abort();
}

#[tokio::test]
async fn test_vault_security_and_utf8_regression_guards() {
    use std::io::Write;

    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Create + overwrite to produce a real .snapshots/*.bak file, then verify hidden read is rejected (400)
    client
        .post(format!("{base}/api/vault/write"))
        .form(&[("path", "sec/target.md"), ("content", "v1")])
        .send()
        .await
        .unwrap();
    client
        .post(format!("{base}/api/vault/write"))
        .form(&[("path", "sec/target.md"), ("content", "v2")])
        .send()
        .await
        .unwrap();
    let snaps: serde_json::Value = client
        .get(format!("{base}/api/vault/snapshots"))
        .query(&[("path", "sec/target.md")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let snap_id = snaps["snapshots"][0]["id"].as_str().unwrap();
    let hidden_read = client
        .get(format!("{base}/api/vault/read"))
        .query(&[("path", format!(".snapshots/sec/target.md/{snap_id}"))])
        .send()
        .await
        .unwrap();
    assert_eq!(hidden_read.status(), 400);

    // Multi-byte UTF-8 Notion ZIP filenames > 33 bytes (landing mid-character at len - 32) must not panic
    let mut utf8_zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut utf8_zip_buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        // 51 UTF-8 bytes without UUID suffix -> len - 32 = 19 (mid-character in 3-byte CJK)
        zw.start_file("日本語日本語日本語日本語日本語メモ.md", opts)
            .unwrap();
        zw.write_all(b"# CJK Note\nSafe").unwrap();
        // Multi-byte UTF-8 prefix WITH valid 32-hex Notion UUID
        zw.start_file(
            "会議メモ 🚀 0123456789abcdef0123456789abcdef.md",
            opts,
        )
        .unwrap();
        zw.write_all(b"# UUID Stripped\nOk").unwrap();
        zw.finish().unwrap();
    }
    let utf8_form = reqwest::multipart::Form::new()
        .part(
            "file",
            reqwest::multipart::Part::bytes(utf8_zip_buf.into_inner()).file_name("notion.zip"),
        )
        .text("folder", "Utf8Import");
    let utf8_resp = client
        .post(format!("{base}/api/vault/import"))
        .multipart(utf8_form)
        .send()
        .await
        .unwrap();
    assert_eq!(utf8_resp.status(), 200);
    let utf8_json: serde_json::Value = utf8_resp.json().await.unwrap();
    assert_eq!(utf8_json["count"], 2);
    let imported: Vec<String> = utf8_json["imported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(imported.iter().any(|p| p == "Utf8Import/日本語日本語日本語日本語日本語メモ.md"));
    assert!(imported.iter().any(|p| p == "Utf8Import/会議メモ 🚀.md"));

    // Streaming > 25 MiB upload rejected with 413
    let too_big = vec![b'x'; 25 * 1024 * 1024 + 1024];
    let big_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(too_big).file_name("huge.md"))
        .text("folder", "Imported");
    let big_resp = client
        .post(format!("{base}/api/vault/import"))
        .multipart(big_form)
        .send()
        .await
        .unwrap();
    assert_eq!(big_resp.status(), 413);

    // Oversized folder field (> 4 KiB) rejected with 413
    let big_folder_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(b"ok".to_vec()).file_name("a.md"))
        .text("folder", "a".repeat(5000));
    let folder_resp = client
        .post(format!("{base}/api/vault/import"))
        .multipart(big_folder_form)
        .send()
        .await
        .unwrap();
    assert_eq!(folder_resp.status(), 413);

    // Cumulative ZIP bomb (> 50 MiB total across small deflated entries) rejected with 413 and rolled back
    let mut bomb_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut bomb_buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let chunk = vec![b'A'; 9 * 1024 * 1024];
        for i in 0..6 {
            zw.start_file(format!("part_{i}.md"), opts).unwrap();
            zw.write_all(&chunk).unwrap();
        }
        zw.finish().unwrap();
    }
    let bomb_zip = bomb_buf.into_inner();
    assert!(bomb_zip.len() < 1024 * 1024); // highly compressible
    let bomb_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(bomb_zip).file_name("bomb.zip"))
        .text("folder", "BombOut");
    let bomb_resp = client
        .post(format!("{base}/api/vault/import"))
        .multipart(bomb_form)
        .send()
        .await
        .unwrap();
    assert_eq!(bomb_resp.status(), 413);
    let bomb_dir = tmp.path().join("vault").join("BombOut");
    let leftover_bomb_files: Vec<_> = std::fs::read_dir(&bomb_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    assert!(leftover_bomb_files.is_empty());

    // Aborted ZIP bomb colliding with a pre-existing note must NOT delete that pre-existing note
    let keep_dir = tmp.path().join("vault").join("BombCollide");
    std::fs::create_dir_all(&keep_dir).unwrap();
    let existing_note = keep_dir.join("part_0.md");
    std::fs::write(&existing_note, b"PREEXISTING_IMPORTANT_NOTE").unwrap();

    let mut collide_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut collide_buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let chunk = vec![b'B'; 9 * 1024 * 1024];
        for i in 0..6 {
            zw.start_file(format!("part_{i}.md"), opts).unwrap();
            zw.write_all(&chunk).unwrap();
        }
        zw.finish().unwrap();
    }
    let collide_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(collide_buf.into_inner()).file_name("collide.zip"))
        .text("folder", "BombCollide");
    let collide_resp = client
        .post(format!("{base}/api/vault/import"))
        .multipart(collide_form)
        .send()
        .await
        .unwrap();
    assert_eq!(collide_resp.status(), 413);
    assert!(existing_note.exists(), "pre-existing colliding note must survive aborted ZIP import");
    for i in 1..6 {
        assert!(!keep_dir.join(format!("part_{i}.md")).exists(), "newly created entry part_{i}.md must be rolled back");
    }

    handle.abort();
}

#[tokio::test]
async fn test_cloud_webdav_401_and_oversized_propfind_fail_cleanly() {
    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::{header, StatusCode};
    use axum::response::Response;
    use axum::Router;

    let mock_app = Router::new().fallback(|req: Request| async move {
        let path = req.uri().path();
        if path.starts_with("/unauth") {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::from("Unauthorized"))
                .unwrap();
        }
        if path.starts_with("/huge") && req.method().as_str() == "PROPFIND" {
            let xml = format!(
                "<D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
                "x".repeat(2 * 1024 * 1024 + 4096)
            );
            return Response::builder()
                .status(StatusCode::MULTI_STATUS)
                .header(header::CONTENT_TYPE, "application/xml")
                .body(Body::from(xml))
                .unwrap();
        }
        Response::builder().status(StatusCode::NOT_FOUND).body(Body::empty()).unwrap()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let mock_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // 401 on browse & import must NOT return fake demo files or create placeholders
    client
        .post(format!("{base}/api/cloud/configs/webdav"))
        .json(&json!({ "url": format!("http://{mock_addr}/unauth"), "enabled": true }))
        .send()
        .await
        .unwrap();
    let b401: serde_json::Value = client
        .get(format!("{base}/api/cloud/browse/webdav"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(b401["files"].as_array().unwrap().len(), 0);
    assert!(b401["error"].as_str().unwrap().contains("401"));

    let i401: serde_json::Value = client
        .post(format!("{base}/api/cloud/import"))
        .json(&json!({ "provider": "webdav", "remote_path": "/secret.mp4" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(i401["success"], false);
    assert!(!tmp.path().join("uploads").join("secret.mp4").exists());

    // > 2 MiB PROPFIND XML body capped safely with error JSON
    client
        .post(format!("{base}/api/cloud/configs/webdav"))
        .json(&json!({ "url": format!("http://{mock_addr}/huge"), "enabled": true }))
        .send()
        .await
        .unwrap();
    let bhuge: serde_json::Value = client
        .get(format!("{base}/api/cloud/browse/webdav"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bhuge["files"].as_array().unwrap().len(), 0);
    assert!(bhuge["error"].as_str().unwrap().contains("2 MiB"));

    mock_handle.abort();
    handle.abort();
}
