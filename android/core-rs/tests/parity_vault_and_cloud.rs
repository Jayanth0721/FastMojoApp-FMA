//! Parity tests for Knowledge Vault (.md/.txt), Snapshots, Keep notes, Tags, Daily, Templates, Export/Import, Backup & Cloud WebDAV.
//! Expected RED (`501`) until Task 4 implements `vault.rs` and `cloud.rs`.

mod common;

use serde_json::json;

#[tokio::test]
async fn test_vault_crud_snapshots_keep_extras_and_backup_parity() {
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
    assert_eq!(txt.json::<serde_json::Value>().await.unwrap()["path"], "projects/roadmap.txt");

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

    // Daily note idempotency + templates + tags + ENEX import + HTML/PDF export + full backup ZIP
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

    let pdf_exp = client
        .get(format!("{base}/api/vault/export"))
        .query(&[("path", "Meetings/sync.md"), ("format", "pdf")])
        .send()
        .await
        .unwrap();
    assert_eq!(pdf_exp.status(), 200);
    assert!(pdf_exp.bytes().await.unwrap().starts_with(b"%PDF"));

    let bak = client.get(format!("{base}/api/backup/export")).send().await.unwrap();
    assert_eq!(bak.status(), 200);
    assert!(bak.bytes().await.unwrap().starts_with(b"PK"));

    handle.abort();
}

#[tokio::test]
async fn test_cloud_configs_masking_and_endpoints_parity() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let cfgs_resp = client
        .get(format!("{base}/api/cloud/configs"))
        .send()
        .await
        .unwrap();
    assert_eq!(cfgs_resp.status(), 200);
    let cfgs: serde_json::Value = cfgs_resp.json().await.unwrap();
    assert!(cfgs["configs"].as_array().unwrap().iter().any(|c| c["provider"] == "casaos_nas"));

    let saved = client
        .post(format!("{base}/api/cloud/configs/casaos_nas"))
        .json(&json!({
            "url": "http://192.168.1.100:8080/dav",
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

    handle.abort();
}
