//! Parity tests for Knowledge Vault (.md/.txt), Snapshots, Keep notes, Tags, Daily, Templates, Export/ENEX Import, Backup & Cloud WebDAV.
//! Expected RED (`501`) until Task 4 implements `vault.rs` and `cloud.rs`.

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
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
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

    // Browse, test, and import endpoints must respond with contract JSON cleanly
    let test_conn = client.post(format!("{base}/api/cloud/test/casaos_nas")).send().await.unwrap();
    assert_eq!(test_conn.status(), 200);
    assert!(test_conn.json::<serde_json::Value>().await.unwrap().get("ok").is_some());

    let browse = client.get(format!("{base}/api/cloud/browse/casaos_nas")).send().await.unwrap();
    assert_eq!(browse.status(), 200);
    assert!(browse.json::<serde_json::Value>().await.unwrap().get("files").is_some());

    let imp = client
        .post(format!("{base}/api/cloud/import"))
        .json(&json!({ "provider": "casaos_nas", "remote_path": "/Movies/SampleMovie.mp4" }))
        .send()
        .await
        .unwrap();
    assert_eq!(imp.status(), 200);

    handle.abort();
}
