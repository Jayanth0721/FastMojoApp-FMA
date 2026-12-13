//! Full 22-endpoint PDF Studio parity tests (MuPDF NDK + lopdf + ML Kit OCR bridge).
//! Expected RED (`501`) until Task 6 implements `pdf_core.rs`, `pdf_edit.rs`, and `PdfOcrBridge.kt`.

mod common;

use serde_json::json;

fn pdf_form(name: &str, bytes: Vec<u8>) -> reqwest::multipart::Form {
    reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(bytes)
            .file_name(name.to_string())
            .mime_str("application/pdf")
            .unwrap(),
    )
}

async fn dl_converted(client: &reqwest::Client, base: &str, fname: &str) -> Vec<u8> {
    let resp = client
        .get(format!("{base}/api/convert/download/{fname}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    resp.bytes().await.unwrap().to_vec()
}

#[tokio::test]
async fn test_all_22_pdf_studio_endpoints_parity() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();
    let img_a = common::make_rgba_png(680, 180);
    let text_pdf = common::make_text_pdf(&["FASTMOJO PAGE ONE", "FASTMOJO PAGE TWO"]);

    // 1. Scan images -> PDF
    let scan_form = reqwest::multipart::Form::new()
        .part("files", reqwest::multipart::Part::bytes(img_a.clone()).file_name("a.png"))
        .part("files", reqwest::multipart::Part::bytes(img_a.clone()).file_name("b.png"))
        .text("scan_enhance", "true")
        .text("page_size", "a4")
        .text("output_name", "_and_scan");
    let scan_resp = client
        .post(format!("{base}/api/pdf/images-to-pdf"))
        .multipart(scan_form)
        .send()
        .await
        .unwrap();
    assert_eq!(scan_resp.status(), 200);
    let r_scan: serde_json::Value = scan_resp.json().await.unwrap();
    assert_eq!(r_scan["success"], true);
    assert_eq!(r_scan["pages"], 2);

    // 2. Inspect PDF
    let insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(insp["success"], true);
    assert_eq!(insp["page_count"], 2);

    // 3. Merge + 4. Organize + 5. Page Numbers + Watermark
    let merge_form = reqwest::multipart::Form::new()
        .part("files", reqwest::multipart::Part::bytes(text_pdf.clone()).file_name("1.pdf"))
        .part("files", reqwest::multipart::Part::bytes(text_pdf.clone()).file_name("2.pdf"))
        .text("output_name", "_and_merge");
    let r_merge: serde_json::Value = client
        .post(format!("{base}/api/pdf/merge"))
        .multipart(merge_form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_merge["pages"], 4);

    let r_org: serde_json::Value = client
        .post(format!("{base}/api/pdf/organize"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("pages_spec", "2").text("rotate_deg", "90"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_org["pages"], 1);

    let r_num: serde_json::Value = client
        .post(format!("{base}/api/pdf/page-numbers"))
        .multipart(
            pdf_form("doc.pdf", text_pdf.clone())
                .text("template", "Page {n} of {total}")
                .text("watermark", "INTERNAL"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_num["success"], true);
    let numbered_bytes = dl_converted(&client, &base, r_num["filename"].as_str().unwrap()).await;

    // 6. Stamp image + 7. Annotate text + 8. Cards Workbench + 9. Markup + Redaction search verification
    let r_sig: serde_json::Value = client
        .post(format!("{base}/api/pdf/stamp-image"))
        .multipart(
            pdf_form("doc.pdf", text_pdf.clone())
                .part("image", reqwest::multipart::Part::bytes(img_a.clone()).file_name("sig.png"))
                .text("page_spec", "last"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_sig["pages_stamped"], 1);

    let r_ann: serde_json::Value = client
        .post(format!("{base}/api/pdf/annotate-text"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("page_num", "1").text("text", "Approved"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_ann["success"], true);
    let ann_bytes = dl_converted(&client, &base, r_ann["filename"].as_str().unwrap()).await;

    let r_cards: serde_json::Value = client
        .post(format!("{base}/api/pdf/apply-cards"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text(
            "cards_json",
            r#"[{"source_page":2,"rotate":90},{"source_page":1,"rotate":0},{"source_page":2,"rotate":0}]"#,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_cards["pages"], 3);

    // Search + Structural Redact -> verify hit disappears
    let srch: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("num.pdf", numbered_bytes.clone()).text("query", "FASTMOJO PAGE ONE"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let hit = &srch["matches"][0];
    let red_items = json!([{
        "kind": "redact",
        "page": hit["page"],
        "x_pct": (hit["x_pct"].as_f64().unwrap() - 1.0).max(0.0),
        "y_pct": (hit["y_pct"].as_f64().unwrap() - 1.0).max(0.0),
        "w_pct": hit["w_pct"].as_f64().unwrap() + 2.0,
        "h_pct": hit["h_pct"].as_f64().unwrap() + 2.0,
        "color": "#000000",
        "text": ""
    }]);
    let r_red: serde_json::Value = client
        .post(format!("{base}/api/pdf/markup"))
        .multipart(pdf_form("num.pdf", numbered_bytes.clone()).text("items_json", red_items.to_string()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_red["success"], true);
    let redacted_bytes = dl_converted(&client, &base, r_red["filename"].as_str().unwrap()).await;
    let srch_after: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("red.pdf", redacted_bytes).text("query", "FASTMOJO PAGE ONE"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(srch_after["matches"].as_array().unwrap().len(), 0);

    // 10. AES-256 lock -> inspect locked (0 pages) -> inspect unlocked (2 pages)
    let r_sec: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("title", "Contract 2026").text("new_password", "secret123"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let enc_bytes = dl_converted(&client, &base, r_sec["filename"].as_str().unwrap()).await;
    let locked: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("enc.pdf", enc_bytes.clone()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(locked["encrypted"], true);
    assert_eq!(locked["page_count"], 0);
    let unlocked: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("enc.pdf", enc_bytes).text("password", "secret123"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unlocked["page_count"], 2);
    assert_eq!(unlocked["title"], "Contract 2026");

    // 11. Split ZIP + Render Page + Thumbnails + Compress + Compare + Forms + Cert + Standards + Guided Pipeline
    let r_split: serde_json::Value = client
        .post(format!("{base}/api/pdf/split-zip"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("chunk_size", "1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_split["pages"], 2);

    let r_ren: serde_json::Value = client
        .post(format!("{base}/api/pdf/render-page"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("page_num", "1").text("zoom", "1.2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(r_ren["image"].as_str().unwrap().starts_with("data:image/png;base64,"));

    let r_th: serde_json::Value = client
        .post(format!("{base}/api/pdf/thumbnails"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("max_pages", "5"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_th["thumbnails"].as_array().unwrap().len(), 2);

    let r_cmp: serde_json::Value = client
        .post(format!("{base}/api/pdf/compare"))
        .multipart(
            reqwest::multipart::Form::new()
                .part("file_a", reqwest::multipart::Part::bytes(text_pdf.clone()).file_name("a.pdf"))
                .part("file_b", reqwest::multipart::Part::bytes(ann_bytes).file_name("b.pdf")),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(r_cmp["changed_pages"].as_u64().unwrap() >= 1);

    let r_form_new: serde_json::Value = client
        .post(format!("{base}/api/pdf/forms/apply"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text(
            "new_fields_json",
            r#"[{"name":"applicant","kind":"text","page":1,"x_pct":12,"y_pct":25,"w_pct":30,"h_pct":5,"value":"Ada"}]"#,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let form_bytes = dl_converted(&client, &base, r_form_new["filename"].as_str().unwrap()).await;
    let r_form_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/forms/inspect"))
        .multipart(pdf_form("form.pdf", form_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_form_insp["fields"].as_array().unwrap().len(), 1);

    let r_cert: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/sign"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("signer_name", "Jayanth Studio"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let signed_bytes = dl_converted(&client, &base, r_cert["filename"].as_str().unwrap()).await;
    let r_cert_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/inspect"))
        .multipart(pdf_form("signed.pdf", signed_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_cert_insp["count"], 1);
    assert_eq!(r_cert_insp["signatures"][0]["intact"], true);

    let r_std: serde_json::Value = client
        .post(format!("{base}/api/pdf/standards"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("fix_issues", "true"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_std["after"]["compliant"], true);

    let r_pipe: serde_json::Value = client
        .post(format!("{base}/api/pdf/guided-pipeline"))
        .multipart(pdf_form("doc.pdf", text_pdf).text(
            "steps_json",
            r#"[{"op":"stamp","text":"DRAFT"},{"op":"page_numbers"},{"op":"standards"},{"op":"compress"}]"#,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_pipe["steps_applied"].as_array().unwrap().len(), 4);

    handle.abort();
}
