//! Parity tests for Format Wheel / Convert Studio: Data, Subtitles, Archives, Images, Docs, List/Delete & Async Jobs.
//! Expected RED (`501`) until Task 5 implements `convert_data.rs` and `convert_docs_media.rs`.

mod common;

use std::io::Cursor;

async fn upload_convert(
    client: &reqwest::Client,
    base: &str,
    name: &str,
    bytes: Vec<u8>,
    target: &str,
) -> serde_json::Value {
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(name.to_string())
        .mime_str("application/octet-stream")
        .unwrap();
    let form = reqwest::multipart::Form::new()
        .part("file", part)
        .text("target_format", target.to_string());
    let resp = client
        .post(format!("{base}/api/convert"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "convert {name} -> {target}");
    resp.json().await.unwrap()
}

#[tokio::test]
async fn test_convert_formats_images_docs_list_delete_batch_zip_and_traversal_parity() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Format matrix parity
    let fmts_resp = client.get(format!("{base}/api/convert/formats")).send().await.unwrap();
    assert_eq!(fmts_resp.status(), 200);
    let fmts: serde_json::Value = fmts_resp.json().await.unwrap();
    for key in ["pdf", "docx", "txt", "png", "jpg", "webp", "json", "yaml", "toml", "srt", "vtt", "zip", "mp4a", "m4a", "pptx"] {
        assert!(fmts["formats"].get(key).is_some(), "missing format {key}");
    }

    // Unsupported extension -> graceful success=false
    let bad = upload_convert(&client, &base, "notes.xyz", b"hello".to_vec(), "txt").await;
    assert_eq!(bad["success"], false);

    // RGBA PNG -> JPG -> WEBP roundtrip
    let png = common::make_rgba_png(32, 32);
    let to_jpg = upload_convert(&client, &base, "sample.png", png, "jpg").await;
    assert_eq!(to_jpg["success"], true);
    let jpg_name = to_jpg["filename"].as_str().unwrap().to_string();
    let jpg_bytes = client
        .get(format!("{base}/api/convert/download/{jpg_name}"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap()
        .to_vec();
    let to_webp = upload_convert(&client, &base, &jpg_name, jpg_bytes, "webp").await;
    assert_eq!(to_webp["success"], true);

    // Documents & Slides (txt -> pptx, txt -> pdf, csv -> xlsx, rtf -> txt)
    assert_eq!(
        upload_convert(&client, &base, "slides.txt", b"# Title\nBullet".to_vec(), "pptx").await["success"],
        true
    );
    let doc_out = upload_convert(&client, &base, "doc.txt", b"Hello PDF".to_vec(), "pdf").await;
    assert_eq!(doc_out["success"], true);
    let doc_name = doc_out["filename"].as_str().unwrap();
    assert_eq!(
        upload_convert(&client, &base, "data.csv", b"Name,Age\nAda,30".to_vec(), "xlsx").await["success"],
        true
    );
    assert_eq!(
        upload_convert(&client, &base, "note.rtf", br#"{\rtf1\ansi Hello RTF}"#.to_vec(), "txt").await["success"],
        true
    );

    // List & Delete converted files
    let list_resp = client.get(format!("{base}/api/convert/list")).send().await.unwrap();
    assert_eq!(list_resp.status(), 200);
    let listed: serde_json::Value = list_resp.json().await.unwrap();
    assert!(listed["files"].as_array().unwrap().iter().any(|f| f["filename"] == doc_name));

    let del_resp = client
        .delete(format!("{base}/api/convert/delete/{doc_name}"))
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), 200);

    // Batch ZIP download validated via ZipArchive parser
    let zip_res = client.get(format!("{base}/api/convert/batch-zip")).send().await.unwrap();
    assert_eq!(zip_res.status(), 200);
    let zip_bytes = zip_res.bytes().await.unwrap();
    let archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).expect("valid batch zip");
    assert!(!archive.is_empty());

    let trav = client
        .get(format!("{base}/api/convert/download/..%2Fsettings.json"))
        .send()
        .await
        .unwrap();
    assert!(matches!(trav.status().as_u16(), 400 | 404));

    let del_trav = client
        .delete(format!("{base}/api/convert/delete/..%2Fsettings.json"))
        .send()
        .await
        .unwrap();
    assert!(matches!(del_trav.status().as_u16(), 400 | 404));

    let del_hidden = client
        .delete(format!("{base}/api/convert/delete/.hidden"))
        .send()
        .await
        .unwrap();
    assert!(matches!(del_hidden.status().as_u16(), 400 | 404));

    // Verify WEBP output has genuine RIFF....WEBP magic header
    let webp_name = to_webp["filename"].as_str().unwrap();
    let webp_bytes = client
        .get(format!("{base}/api/convert/download/{webp_name}"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(
        webp_bytes.len() >= 12 && &webp_bytes[0..4] == b"RIFF" && &webp_bytes[8..12] == b"WEBP",
        "invalid WEBP header"
    );

    handle.abort();
}

#[tokio::test]
async fn test_structured_data_subtitles_archives_and_async_jobs_parity() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // Structured data roundtrips
    let sample_json = br#"[{"name":"FastMojo","version":3},{"name":"Vault","version":2}]"#.to_vec();
    for tgt in ["yaml", "toml", "xml", "jsonl", "xlsx"] {
        let out = upload_convert(&client, &base, "data.json", sample_json.clone(), tgt).await;
        assert_eq!(out["success"], true, "json -> {tgt}");
        let fname = out["filename"].as_str().unwrap();
        let dl = client
            .get(format!("{base}/api/convert/download/{fname}"))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .to_vec();
        let back = upload_convert(&client, &base, fname, dl, "json").await;
        assert_eq!(back["success"], true, "{tgt} -> json");
        if tgt == "xlsx" {
            let back_name = back["filename"].as_str().unwrap();
            let back_bytes = client
                .get(format!("{base}/api/convert/download/{back_name}"))
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            let back_json: serde_json::Value = serde_json::from_slice(&back_bytes).unwrap();
            assert_eq!(back_json[0]["name"], "FastMojo");
            assert_eq!(back_json[0]["version"], 3);
            assert_eq!(back_json[1]["name"], "Vault");
            assert_eq!(back_json[1]["version"], 2);
        }
    }

    // Subtitles roundtrips
    let srt = b"1\n00:00:01,000 --> 00:00:03,500\nHello FastMojo\n".to_vec();
    for tgt in ["vtt", "ass", "smi", "lrc"] {
        let out = upload_convert(&client, &base, "subs.srt", srt.clone(), tgt).await;
        assert_eq!(out["success"], true, "srt -> {tgt}");
        let fname = out["filename"].as_str().unwrap();
        let dl = client
            .get(format!("{base}/api/convert/download/{fname}"))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .to_vec();
        assert!(String::from_utf8_lossy(&dl).contains("Hello FastMojo"));
        let back = upload_convert(&client, &base, fname, dl, "srt").await;
        assert_eq!(back["success"], true, "{tgt} -> srt");
    }

    // Archive chain (ZIP -> TAR.GZ -> TAR.BZ2)
    let zip_bytes = common::make_zip_bytes("hello.txt", b"FastMojo Archive Test");
    let tgz = upload_convert(&client, &base, "hello.zip", zip_bytes, "tar.gz").await;
    assert_eq!(tgz["success"], true);
    let tgz_bytes = client
        .get(format!("{base}/api/convert/download/{}", tgz["filename"].as_str().unwrap()))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap()
        .to_vec();
    let tbz = upload_convert(&client, &base, "hello.tar.gz", tgz_bytes, "tar.bz2").await;
    assert_eq!(tbz["success"], true);

    // Archive path-traversal entry rejection over HTTP
    let evil_zip = common::make_zip_bytes("../evil.txt", b"escape");
    let evil_res = upload_convert(&client, &base, "evil.zip", evil_zip, "tar.gz").await;
    assert_eq!(evil_res["success"], false);

    // Async job submission & completion
    let job_form = reqwest::multipart::Form::new()
        .part(
            "file",
            reqwest::multipart::Part::bytes(b"a,b\n1,2\n".to_vec())
                .file_name("job.csv")
                .mime_str("text/csv")
                .unwrap(),
        )
        .text("target_format", "xlsx");
    let sub: serde_json::Value = client
        .post(format!("{base}/api/convert/jobs"))
        .multipart(job_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sub["success"], true);
    let jid = sub["job_id"].as_str().unwrap();

    let mut final_status = serde_json::Value::Null;
    for _ in 0..40 {
        final_status = client
            .get(format!("{base}/api/convert/jobs/{jid}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if matches!(final_status["status"].as_str(), Some("completed" | "failed" | "cancelled")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(final_status["status"], "completed");
    assert_eq!(final_status["progress"], 100);

    let cancel_missing: serde_json::Value = client
        .post(format!("{base}/api/convert/jobs/nonexistent/cancel"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_missing["success"], false);

    // Submit a large conversion job and cancel immediately
    let mut big_csv = String::from("id,name,score\n");
    for i in 0..8_000 {
        big_csv.push_str(&format!("{i},Name_{i},{}\n", i % 50));
    }
    let cancel_form = reqwest::multipart::Form::new()
        .part(
            "file",
            reqwest::multipart::Part::bytes(big_csv.into_bytes())
                .file_name("cancel_me.csv")
                .mime_str("text/csv")
                .unwrap(),
        )
        .text("target_format", "xlsx");
    let cancel_sub: serde_json::Value = client
        .post(format!("{base}/api/convert/jobs"))
        .multipart(cancel_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_sub["success"], true);
    let cjid = cancel_sub["job_id"].as_str().unwrap();
    let cancel_res: serde_json::Value = client
        .post(format!("{base}/api/convert/jobs/{cjid}/cancel"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_res["success"], true);
    assert!(
        matches!(cancel_res["status"].as_str(), Some("cancelled" | "completed")),
        "unexpected cancel status: {cancel_res}"
    );

    handle.abort();
}
