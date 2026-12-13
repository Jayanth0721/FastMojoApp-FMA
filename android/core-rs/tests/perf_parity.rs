//! Performance Parity & Mobile Resource Budget SLO tests.
//! Ensures Android Rust+C/C++ NDK backend matches or beats Desktop Python performance without phone OOM.

mod common;

use std::io::{Cursor, Write};
use std::time::Instant;

use serde_json::json;

/// SLO 1: 64 MiB video Range 206 seeks (< 50 ms TTFB) and chunked streaming throughput without OOM buffering.
#[tokio::test]
async fn perf_streaming_range_206_low_ttfb_and_seek_latency() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let big_path = tmp.path().join("uploads").join("movie_64mb.mp4");
    {
        let mut f = std::fs::File::create(&big_path).unwrap();
        let chunk = vec![0xABu8; 1024 * 1024]; // 1 MiB block
        for idx in 0..64u8 {
            let mut block = chunk.clone();
            block[0] = idx;
            f.write_all(&block).unwrap();
        }
    }

    // Cold range read + mid-file 32 MiB seek + tail range
    for (start, end, expected_tag) in [
        (0usize, 65535usize, 0u8),
        (32 * 1024 * 1024, 32 * 1024 * 1024 + 65535, 32u8),
        (63 * 1024 * 1024, 63 * 1024 * 1024 + 65535, 63u8),
    ] {
        let t0 = Instant::now();
        let mut resp = client
            .get(format!("{base}/uploads/movie_64mb.mp4"))
            .header("Range", format!("bytes={start}-{end}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 206);
        let first_chunk = resp.chunk().await.unwrap().unwrap();
        let ttfb = t0.elapsed();
        assert_eq!(first_chunk[0], expected_tag);
        assert!(
            ttfb.as_millis() < 50,
            "Range seek TTFB too slow: {} ms (SLO < 50 ms)",
            ttfb.as_millis()
        );
    }

    // Stream full 64 MiB file chunk-by-chunk verifying total bytes without loading response in one allocation
    let mut full_resp = client.get(format!("{base}/uploads/movie_64mb.mp4")).send().await.unwrap();
    assert_eq!(full_resp.status(), 200);
    let mut total = 0usize;
    let mut max_chunk = 0usize;
    while let Some(chunk) = full_resp.chunk().await.unwrap() {
        max_chunk = max_chunk.max(chunk.len());
        total += chunk.len();
    }
    assert_eq!(total, 64 * 1024 * 1024);
    assert!(max_chunk <= 512 * 1024, "Stream emitted oversized single chunk: {max_chunk} bytes");

    handle.abort();
}

/// SLO 2: 8 concurrent range readers + host Movie Party control & SSE sync under 250 ms total barrier.
#[tokio::test]
async fn perf_concurrent_range_streams_with_party_control() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::builder().cookie_store(true).build().unwrap();

    std::fs::write(tmp.path().join("uploads").join("party_perf.mp4"), vec![0x5Au8; 8 * 1024 * 1024]).unwrap();
    let party_resp = client
        .post(format!("{base}/api/party/create"))
        .json(&json!({ "filename": "party_perf.mp4", "auth_mode": "otp" }))
        .send()
        .await
        .unwrap();
    assert_eq!(party_resp.status(), 200);
    let party: serde_json::Value = party_resp.json().await.unwrap();
    assert_eq!(party["success"], true);
    let pid = party["party_id"].as_str().unwrap().to_string();
    let host_secret = party["host_secret"].as_str().unwrap().to_string();

    let mut sse_conn = client
        .get(format!("{base}/api/party/{pid}/events"))
        .query(&[("host_secret", host_secret.as_str())])
        .send()
        .await
        .unwrap();
    assert_eq!(sse_conn.status(), 200);

    let t0 = Instant::now();
    let mut joins = Vec::new();
    for i in 0..8usize {
        let c = client.clone();
        let u = format!("{base}/uploads/party_perf.mp4");
        joins.push(tokio::spawn(async move {
            let off = i * 512 * 1024;
            let r = c
                .get(u)
                .header("Range", format!("bytes={off}-{}", off + 65535))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 206);
            assert_eq!(r.bytes().await.unwrap().len(), 65536);
        }));
    }
    let ctrl = client
        .post(format!("{base}/api/party/{pid}/control"))
        .json(&json!({ "host_secret": host_secret, "action": "seek", "position_sec": 125.0 }))
        .send()
        .await
        .unwrap();
    assert_eq!(ctrl.status(), 200);
    let _ = sse_conn.chunk().await.unwrap();
    for j in joins {
        j.await.unwrap();
    }
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 250,
        "Concurrent 8x stream + party SSE control took {} ms (SLO < 250 ms)",
        elapsed.as_millis()
    );

    handle.abort();
}

/// SLO 3: 500 Markdown/TXT Vault notes -> list < 150 ms, full-text search < 200 ms, tag scan < 250 ms.
#[tokio::test]
async fn perf_vault_500_notes_list_search_and_tags() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();
    let vault_root = tmp.path().join("vault");

    for folder in 0..10 {
        let dir = vault_root.join(format!("folder_{folder}"));
        std::fs::create_dir_all(&dir).unwrap();
        for note in 0..50 {
            let needle = if folder == 9 && note == 49 {
                "unique_android_needle_499 #benchmark"
            } else {
                "regular markdown paragraph #project"
            };
            std::fs::write(
                dir.join(format!("note_{note}.md")),
                format!("# Note {folder}-{note}\n\n{needle}\n"),
            )
            .unwrap();
        }
    }

    let t_list = Instant::now();
    let list_res = client.get(format!("{base}/api/vault/list")).send().await.unwrap();
    assert_eq!(list_res.status(), 200);
    assert!(
        t_list.elapsed().as_millis() < 150,
        "500-note list took {} ms (SLO < 150 ms)",
        t_list.elapsed().as_millis()
    );

    let t_search = Instant::now();
    let srch_res: serde_json::Value = client
        .get(format!("{base}/api/vault/search"))
        .query(&[("q", "unique_android_needle_499")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(srch_res["results"].as_array().unwrap().len(), 1);
    assert!(
        t_search.elapsed().as_millis() < 200,
        "500-note search took {} ms (SLO < 200 ms)",
        t_search.elapsed().as_millis()
    );

    let t_tags = Instant::now();
    let tags_res: serde_json::Value = client
        .get(format!("{base}/api/vault/tags"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!tags_res["tags"].as_array().unwrap().is_empty());
    assert!(
        t_tags.elapsed().as_millis() < 250,
        "500-note tag index took {} ms (SLO < 250 ms)",
        t_tags.elapsed().as_millis()
    );

    handle.abort();
}

/// SLO 4: 10k-row CSV -> XLSX (< 2s), 2000x2000 PNG -> WEBP (< 1.5s), and 100-file batch-zip (< 1s).
#[tokio::test]
async fn perf_data_image_and_batch_zip_throughput() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let mut csv_buf = String::from("id,name,score,active\n");
    for i in 0..10_000 {
        csv_buf.push_str(&format!("{i},User_{i},{},true\n", i % 100));
    }
    let t_csv = Instant::now();
    let xlsx_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(csv_buf.into_bytes()).file_name("rows_10k.csv"))
        .text("target_format", "xlsx");
    let xlsx_resp = client
        .post(format!("{base}/api/convert"))
        .multipart(xlsx_form)
        .send()
        .await
        .unwrap();
    assert_eq!(xlsx_resp.status(), 200);
    let xlsx_res: serde_json::Value = xlsx_resp.json().await.unwrap();
    assert_eq!(xlsx_res["success"], true);
    assert!(
        t_csv.elapsed().as_millis() < 2000,
        "10k CSV->XLSX took {} ms (SLO < 2000 ms)",
        t_csv.elapsed().as_millis()
    );

    let big_png = common::make_rgba_png(2000, 2000);
    let t_img = Instant::now();
    let webp_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(big_png).file_name("hero_2k.png"))
        .text("target_format", "webp");
    let webp_res: serde_json::Value = client
        .post(format!("{base}/api/convert"))
        .multipart(webp_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(webp_res["success"], true);
    assert!(
        t_img.elapsed().as_millis() < 1500,
        "2000x2000 PNG->WEBP took {} ms (SLO < 1500 ms)",
        t_img.elapsed().as_millis()
    );

    let conv_dir = tmp.path().join("converted");
    for i in 0..100 {
        std::fs::write(conv_dir.join(format!("item_{i}.txt")), format!("payload {i}")).unwrap();
    }
    let t_zip = Instant::now();
    let batch = client.get(format!("{base}/api/convert/batch-zip")).send().await.unwrap();
    assert_eq!(batch.status(), 200);
    let zip_bytes = batch.bytes().await.unwrap();
    let archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).expect("valid 100-file zip");
    assert!(archive.len() >= 100);
    assert!(
        t_zip.elapsed().as_millis() < 1000,
        "100-file batch-zip took {} ms (SLO < 1000 ms)",
        t_zip.elapsed().as_millis()
    );

    handle.abort();
}

/// SLO 5: 20-page PDF thumbnail generation completes < 2500 ms with per-thumbnail payload cap (< 150 KB).
#[tokio::test]
async fn perf_pdf_20_page_thumbnails_budget() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let pages: Vec<String> = (1..=20).map(|i| format!("FastMojo Perf Page {i}")).collect();
    let refs: Vec<&str> = pages.iter().map(String::as_str).collect();
    let pdf = common::make_text_pdf(&refs);

    let t0 = Instant::now();
    let form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(pdf).file_name("book_20p.pdf"))
        .text("max_pages", "20");
    let resp = client
        .post(format!("{base}/api/pdf/thumbnails"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let json: serde_json::Value = resp.json().await.unwrap();
    let elapsed = t0.elapsed();
    assert_eq!(json["success"], true);
    let thumbs = json["thumbnails"].as_array().unwrap();
    assert_eq!(thumbs.len(), 20);
    for th in thumbs {
        let data_uri = th["image"].as_str().unwrap();
        assert!(data_uri.starts_with("data:image/png;base64,"));
        assert!(data_uri.len() < 205_000, "thumbnail exceeded phone memory budget: {} chars", data_uri.len());
    }
    assert!(
        elapsed.as_millis() < 2500,
        "20-page thumbnail batch took {} ms (SLO < 2500 ms)",
        elapsed.as_millis()
    );

    handle.abort();
}
