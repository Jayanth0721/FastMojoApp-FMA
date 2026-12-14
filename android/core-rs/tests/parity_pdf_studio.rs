//! Full 23-endpoint PDF Studio parity tests (Apache-2.0 PDFium + pure-Rust lopdf/ECDSA + ML Kit OCR bridge).

mod common;

use std::io::Cursor;

use lopdf::dictionary;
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
async fn test_all_23_pdf_studio_endpoints_parity() {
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

    // 6. Stamp image + 7. Annotate text + 8. Offline OCR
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

    let ocr_form = reqwest::multipart::Form::new()
        .part("file", reqwest::multipart::Part::bytes(img_a).file_name("scan.png"))
        .text("output_format", "pdf")
        .text("output_name", "_and_ocr");
    let ocr_resp = client
        .post(format!("{base}/api/pdf/ocr"))
        .multipart(ocr_form)
        .send()
        .await
        .unwrap();
    assert_eq!(ocr_resp.status(), 200);
    let r_ocr: serde_json::Value = ocr_resp.json().await.unwrap();
    assert_eq!(r_ocr["success"], true);

    // 9. Cards Workbench + 10. Search & Structural Redaction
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

    // 11. AES-256 lock -> inspect locked (0 pages) -> inspect unlocked (2 pages)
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

    // 12. Split ZIP (verified via ZipArchive) + 13. Render Page + 14. Thumbnails + 15. Standalone Compress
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
    let split_bytes = dl_converted(&client, &base, r_split["filename"].as_str().unwrap()).await;
    let split_zip = zip::ZipArchive::new(Cursor::new(split_bytes)).expect("valid split zip");
    assert_eq!(split_zip.len(), 2);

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

    let r_comp: serde_json::Value = client
        .post(format!("{base}/api/pdf/compress"))
        .multipart(pdf_form("num.pdf", numbered_bytes).text("output_name", "_and_comp"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_comp["success"], true);
    assert!(r_comp["compressed_bytes"].as_u64().unwrap() > 0);

    // 16. Compare + 17/18. Author & Fill Forms -> Inspect + 19/20. Cert Sign/Inspect + 21. Standards + 22. Guided Pipeline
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
            r#"[{"name":"applicant","kind":"text","page":1,"x_pct":12,"y_pct":25,"w_pct":30,"h_pct":5,"value":"Ada"},{"name":"agreed","kind":"checkbox","page":1,"x_pct":12,"y_pct":35,"w_pct":4,"h_pct":3.5,"value":"false"}]"#,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let authored_bytes = dl_converted(&client, &base, r_form_new["filename"].as_str().unwrap()).await;

    let r_form_fill: serde_json::Value = client
        .post(format!("{base}/api/pdf/forms/apply"))
        .multipart(pdf_form("form.pdf", authored_bytes).text(
            "fill_values_json",
            r#"{"applicant":"Grace Hopper","agreed":"true"}"#,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_form_fill["fields_updated"], 2);
    let filled_bytes = dl_converted(&client, &base, r_form_fill["filename"].as_str().unwrap()).await;

    let r_form_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/forms/inspect"))
        .multipart(pdf_form("filled.pdf", filled_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let fields = r_form_insp["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 2);
    assert!(fields.iter().any(|f| f["name"] == "applicant" && f["value"] == "Grace Hopper"));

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

#[tokio::test]
async fn test_cert_tamper_wrong_password_traversal_and_corrupt_pdf() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();
    let text_pdf = common::make_text_pdf(&["SENSITIVE CONTRACT 2026", "SECOND PAGE"]);

    // 1. Tampering 1 byte outside /Contents flips cert/inspect intact from true -> false.
    let r_cert: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/sign"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("signer_name", "Tamper Check"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_cert["success"], true);
    let mut signed_bytes = dl_converted(&client, &base, r_cert["filename"].as_str().unwrap()).await;
    let ok_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/inspect"))
        .multipart(pdf_form("signed.pdf", signed_bytes.clone()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ok_insp["count"], 1);
    assert_eq!(ok_insp["signatures"][0]["intact"], true);

    // Flip a byte inside the visible `/Reason` string (outside `/Contents`, keeping PDF valid).
    if let Some(pos) = signed_bytes.windows(8).position(|w| w == b"Approved") {
        signed_bytes[pos] = b'X';
    } else {
        signed_bytes[16] ^= 0x01;
    }
    let bad_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/inspect"))
        .multipart(pdf_form("tampered.pdf", signed_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bad_insp["count"], 1);
    assert_eq!(bad_insp["signatures"][0]["intact"], false);

    // 2. Wrong password on AES-256 encrypted PDF returns encrypted: true, page_count: 0.
    let r_enc: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(pdf_form("doc.pdf", text_pdf.clone()).text("new_password", "correct_horse"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_enc["success"], true);
    let enc_bytes = dl_converted(&client, &base, r_enc["filename"].as_str().unwrap()).await;
    let wrong: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("enc.pdf", enc_bytes).text("password", "wrong_pass"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wrong["encrypted"], true);
    assert_eq!(wrong["page_count"], 0);

    // 3. Traversal output_name (`../../evil`) is rejected / never escapes converted/.
    let r_trav: serde_json::Value = client
        .post(format!("{base}/api/pdf/compress"))
        .multipart(pdf_form("doc.pdf", text_pdf).text("output_name", "../../evil"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_trav["success"], false);
    assert!(!tmp.path().join("evil.pdf").exists());
    assert!(!tmp.path().parent().unwrap().join("evil.pdf").exists());

    // 4. Corrupt PDF bytes return graceful success: false JSON without panicking.
    let r_corrupt: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("broken.pdf", b"not-a-pdf-at-all".to_vec()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_corrupt["success"], false);
    assert!(!r_corrupt["error"].as_str().unwrap_or("").is_empty());

    let r_corrupt_ren: serde_json::Value = client
        .post(format!("{base}/api/pdf/render-page"))
        .multipart(pdf_form("broken.pdf", b"%PDF-1.4\ngarbage".to_vec()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r_corrupt_ren["success"], false);

    handle.abort();
}

/// Builds a 1-page PDF with `/Rotate 90` and searchable text `ROTATED SECRET`.
fn make_rotated_90_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content_id = doc.add_object(lopdf::Stream::new(
        lopdf::dictionary! {},
        b"BT /F1 18 Tf 72 720 Td (ROTATED SECRET) Tj ET".to_vec(),
    ));
    let page_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Rotate" => 90,
        "Resources" => lopdf::dictionary! { "Font" => lopdf::dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let cat_id = doc.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Builds a 1-page PDF whose text `FORM XOBJ SECRET` lives inside a positioned Form XObject
/// with a non-identity `/Matrix` `[1 0 0 1 120 300]` AND invoking `cm` transform.
fn make_form_xobject_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let form_id = doc.add_object(lopdf::Stream::new(
        lopdf::dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 60.into()],
            "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 120.into(), 300.into()],
            "Resources" => lopdf::dictionary! { "Font" => lopdf::dictionary! { "F1" => font_id } },
        },
        b"BT /F1 16 Tf 10 20 Td (FORM XOBJ SECRET) Tj ET".to_vec(),
    ));
    let content_id = doc.add_object(lopdf::Stream::new(
        lopdf::dictionary! {},
        b"q 1 0 0 1 50 100 cm /Fm1 Do Q".to_vec(),
    ));
    let page_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => lopdf::dictionary! { "XObject" => lopdf::dictionary! { "Fm1" => form_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let cat_id = doc.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Builds a 1-page PDF with an undecodable/corrupt FlateDecode content stream.
fn make_undecodable_stream_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(lopdf::Stream::new(
        lopdf::dictionary! { "Filter" => "FlateDecode" },
        b"not-valid-zlib-stream-bytes".to_vec(),
    ));
    let page_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let cat_id = doc.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Builds a 1-page PDF with an indirect `/OpenAction` JavaScript dictionary.
fn make_indirect_js_openaction_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content_id = doc.add_object(lopdf::Stream::new(
        lopdf::dictionary! {},
        b"BT /F1 14 Tf 72 720 Td (STANDARDS TEST) Tj ET".to_vec(),
    ));
    let page_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => lopdf::dictionary! { "Font" => lopdf::dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let js_action_id = doc.add_object(lopdf::dictionary! {
        "S" => "JavaScript",
        "JS" => lopdf::Object::String(b"app.alert('hi');".to_vec(), lopdf::StringFormat::Literal),
    });
    let cat_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "OpenAction" => js_action_id,
    });
    doc.trailer.set("Root", cat_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[tokio::test]
async fn test_round1_redaction_security_cert_and_standards_regressions() {
    let (base, tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // 1. Structural redaction on a 90°-rotated page removes text completely.
    let rot_pdf = make_rotated_90_pdf();
    let srch_rot: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("rot.pdf", rot_pdf.clone()).text("query", "ROTATED SECRET"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!srch_rot["matches"].as_array().unwrap().is_empty(), "expected search hit on rotated page");
    let hit = &srch_rot["matches"][0];
    let rot_items = json!([{
        "kind": "redact",
        "page": hit["page"],
        "x_pct": (hit["x_pct"].as_f64().unwrap() - 1.5).max(0.0),
        "y_pct": (hit["y_pct"].as_f64().unwrap() - 1.5).max(0.0),
        "w_pct": hit["w_pct"].as_f64().unwrap() + 3.0,
        "h_pct": hit["h_pct"].as_f64().unwrap() + 3.0,
    }]);
    let red_rot_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/markup"))
        .multipart(pdf_form("rot.pdf", rot_pdf).text("items_json", rot_items.to_string()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(red_rot_resp["success"], true);
    let red_rot_bytes = dl_converted(&client, &base, red_rot_resp["filename"].as_str().unwrap()).await;
    let srch_rot_after: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("rot_after.pdf", red_rot_bytes).text("query", "ROTATED SECRET"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(srch_rot_after["matches"].as_array().unwrap().len(), 0);

    // 2. Structural redaction inside a Form XObject with non-identity /Matrix removes text completely.
    let form_pdf = make_form_xobject_pdf();
    let srch_form: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("form.pdf", form_pdf.clone()).text("query", "FORM XOBJ SECRET"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!srch_form["matches"].as_array().unwrap().is_empty(), "expected search hit in Form XObject");
    let fhit = &srch_form["matches"][0];
    let form_items = json!([{
        "kind": "redact",
        "page": fhit["page"],
        "x_pct": (fhit["x_pct"].as_f64().unwrap() - 1.5).max(0.0),
        "y_pct": (fhit["y_pct"].as_f64().unwrap() - 1.5).max(0.0),
        "w_pct": fhit["w_pct"].as_f64().unwrap() + 3.0,
        "h_pct": fhit["h_pct"].as_f64().unwrap() + 3.0,
    }]);
    let red_form_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/markup"))
        .multipart(pdf_form("form.pdf", form_pdf).text("items_json", form_items.to_string()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(red_form_resp["success"], true, "form redact failed: {red_form_resp}");
    let red_form_bytes = dl_converted(&client, &base, red_form_resp["filename"].as_str().unwrap()).await;
    let srch_form_after: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("form_after.pdf", red_form_bytes).text("query", "FORM XOBJ SECRET"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(srch_form_after["matches"].as_array().unwrap().len(), 0);

    // 3. Redaction fails closed on undecodable content stream (does NOT write output PDF).
    let bad_stream = make_undecodable_stream_pdf();
    let bad_red_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/markup"))
        .multipart(
            pdf_form("bad.pdf", bad_stream)
                .text("items_json", r#"[{"kind":"redact","page":1,"x_pct":5,"y_pct":5,"w_pct":50,"h_pct":20}]"#)
                .text("output_name", "should_not_exist"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bad_red_resp["success"], false);
    assert!(!tmp.path().join("converted").join("should_not_exist.pdf").exists());

    // 4. security-meta preserves encryption on metadata-only edit, and remove_password=true unlocks cleanly.
    let base_pdf = common::make_text_pdf(&["PAGE ONE", "PAGE TWO"]);
    let enc_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(pdf_form("doc.pdf", base_pdf).text("new_password", "vaultpw").text("title", "Original"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let enc_bytes = dl_converted(&client, &base, enc_resp["filename"].as_str().unwrap()).await;

    let meta_only_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(
            pdf_form("enc.pdf", enc_bytes.clone())
                .text("current_password", "vaultpw")
                .text("title", "Updated Title"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(meta_only_resp["success"], true);
    let still_enc = dl_converted(&client, &base, meta_only_resp["filename"].as_str().unwrap()).await;

    let locked_again: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("still.pdf", still_enc.clone()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(locked_again["encrypted"], true);
    assert_eq!(locked_again["page_count"], 0);

    let unlocked_again: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("still.pdf", still_enc.clone()).text("password", "vaultpw"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unlocked_again["page_count"], 2);
    assert_eq!(unlocked_again["title"], "Updated Title");

    let remove_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(
            pdf_form("enc.pdf", still_enc)
                .text("current_password", "vaultpw")
                .text("remove_password", "true"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remove_resp["success"], true);
    let plain_bytes = dl_converted(&client, &base, remove_resp["filename"].as_str().unwrap()).await;
    let plain_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/inspect"))
        .multipart(pdf_form("plain.pdf", plain_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(plain_insp["encrypted"], false);
    assert_eq!(plain_insp["page_count"], 2);

    // 5. cert/sign rejects 0-byte pfx_file; cert/inspect rejects altered byte inside /ByteRange hex gap.
    let zero_pfx_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/sign"))
        .multipart(
            pdf_form("doc.pdf", common::make_text_pdf(&["SIGN ME"]))
                .part("pfx_file", reqwest::multipart::Part::bytes(vec![]).file_name("empty.pfx")),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(zero_pfx_resp["success"], false);

    let ok_sign: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/sign"))
        .multipart(pdf_form("doc.pdf", common::make_text_pdf(&["SIGN ME"])).text("signer_name", "Gap Test"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ok_sign["success"], true);
    let mut gap_tampered = dl_converted(&client, &base, ok_sign["filename"].as_str().unwrap()).await;
    let key = b"/Contents <";
    let cpos = gap_tampered.windows(key.len()).position(|w| w == key).unwrap() + key.len();
    // Flip a hex character in the trailing zero-padding inside `[b..c]` (outside signed ByteRange!).
    gap_tampered[cpos + 1500] = b'F';
    let gap_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/inspect"))
        .multipart(pdf_form("gap.pdf", gap_tampered))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(gap_insp["count"], 1);
    assert_eq!(gap_insp["signatures"][0]["intact"], false);

    // 6. standards strips indirect /OpenAction JS and reports before.encryption_free=false when unlocked with password.
    let js_pdf = make_indirect_js_openaction_pdf();
    let enc_js_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(pdf_form("js.pdf", js_pdf).text("new_password", "stdpw"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let enc_js_bytes = dl_converted(&client, &base, enc_js_resp["filename"].as_str().unwrap()).await;
    let std_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/standards"))
        .multipart(
            pdf_form("js_enc.pdf", enc_js_bytes)
                .text("password", "stdpw")
                .text("fix_issues", "true"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(std_resp["success"], true);
    assert_eq!(std_resp["before"]["encryption_free"], false);
    assert_eq!(std_resp["before"]["js_free"], false);
    assert!(std_resp["before"]["js_count"].as_u64().unwrap() >= 1);
    assert_eq!(std_resp["after"]["encryption_free"], true);
    assert_eq!(std_resp["after"]["js_free"], true);
    assert_eq!(std_resp["after"]["compliant"], true);

    handle.abort();
}

/// Builds a multi-page PDF where `/Font` (with indirect child `/Encoding`), `/MediaBox`, and
/// `/CropBox` live ONLY on `/Pages` (not on individual `/Page` dictionaries).
fn make_inherited_resources_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let enc_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Encoding",
        "BaseEncoding" => "WinAnsiEncoding",
    });
    let font_id = doc.add_object(lopdf::dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => enc_id,
    });
    let mut kids = Vec::new();
    for i in 1..=3 {
        let content_id = doc.add_object(lopdf::Stream::new(
            lopdf::dictionary! {},
            format!("BT /F1 16 Tf 72 600 Td (INHERITED FONT PAGE {i}) Tj ET").into_bytes(),
        ));
        let page_id = doc.add_object(lopdf::dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
        });
        kids.push(page_id.into());
    }
    doc.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(lopdf::dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => 3,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "CropBox" => vec![0.into(), 0.into(), 500.into(), 700.into()],
            "Resources" => lopdf::dictionary! {
                "Font" => lopdf::dictionary! { "F1" => font_id },
            },
        }),
    );
    let cat_id = doc.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn assert_no_dangling_refs(doc: &lopdf::Document, obj: &lopdf::Object, seen: &mut std::collections::HashSet<lopdf::ObjectId>) {
    match obj {
        lopdf::Object::Reference(id) => {
            assert!(
                doc.objects.contains_key(id),
                "dangling indirect reference {id:?} missing from chunk doc.objects"
            );
            if seen.insert(*id) {
                assert_no_dangling_refs(doc, doc.objects.get(id).unwrap(), seen);
            }
        }
        lopdf::Object::Array(items) => {
            for item in items {
                assert_no_dangling_refs(doc, item, seen);
            }
        }
        lopdf::Object::Dictionary(dict) => {
            for (_, v) in dict.iter() {
                assert_no_dangling_refs(doc, v, seen);
            }
        }
        lopdf::Object::Stream(stream) => {
            for (_, v) in stream.dict.iter() {
                assert_no_dangling_refs(doc, v, seen);
            }
        }
        _ => {}
    }
}

/// Builds a valid PDF 1.5 with a Flate-compressed cross-reference stream whose trailer carries
/// `/Type /XRef`, `/W`, `/Index`, `/Filter`, `/DecodeParms`, `/Length`, `/Info`, `/ID`, and
/// Catalog `/Outlines` (plus optional `/XRefStm` entry).
fn make_xref_stream_pdf() -> Vec<u8> {
    use std::io::Write;
    let stream_body = b"BT /F1 14 Tf 72 720 Td (XREF STREAM OK) Tj ET";
    let objs: Vec<(u32, Vec<u8>)> = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>".to_vec()),
        (4, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()),
        (5, b"<< /Type /Outlines /Count 0 >>".to_vec()),
        (6, format!("<< /Length {} >>\nstream\n{}\nendstream", stream_body.len(), std::str::from_utf8(stream_body).unwrap()).into_bytes()),
        (7, b"<< /Title (XRef Stream Title) >>".to_vec()),
    ];

    let mut pdf = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: Vec<u32> = vec![0; 9]; // index 0..=8 (8 is XRef stream)
    for (num, body) in &objs {
        offsets[*num as usize] = pdf.len() as u32;
        pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_offset = pdf.len() as u32;
    offsets[8] = xref_offset;

    // Build W [1 4 2] binary xref table for objects 0..=8.
    let mut raw_xref = Vec::with_capacity(9 * 7);
    raw_xref.extend_from_slice(&[0u8, 0, 0, 0, 0, 0xFF, 0xFF]); // obj 0 free
    for &off in &offsets[1..=8] {
        raw_xref.push(1);
        raw_xref.extend_from_slice(&off.to_be_bytes());
        raw_xref.extend_from_slice(&0u16.to_be_bytes());
    }
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&raw_xref).unwrap();
    let zxref = enc.finish().unwrap();

    pdf.extend_from_slice(
        format!(
            "8 0 obj\n\
             << /Type /XRef /Size 9 /Root 1 0 R /Info 7 0 R \
             /ID [<0102030405060708090a0b0c0d0e0f10> <0102030405060708090a0b0c0d0e0f10>] \
             /W [1 4 2] /Index [0 9] /Filter /FlateDecode \
             /DecodeParms << /Columns 7 /Predictor 1 >> /Length {} >>\n\
             stream\n",
            zxref.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(&zxref);
    pdf.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes());
    pdf
}

fn extract_last_classic_trailer_bytes(pdf: &[u8]) -> &[u8] {
    let needle = b"\ntrailer\n";
    let start = pdf
        .windows(needle.len())
        .rposition(|w| w == needle)
        .expect("expected classic trailer in signed PDF")
        + needle.len();
    let end_rel = pdf[start..]
        .windows(b"\nstartxref\n".len())
        .position(|w| w == b"\nstartxref\n")
        .expect("expected startxref after trailer");
    &pdf[start..start + end_rel]
}

fn has_pdf_dict_key(dict_bytes: &[u8], key: &str) -> bool {
    let needle = format!("/{key}");
    let nb = needle.as_bytes();
    dict_bytes.windows(nb.len() + 1).any(|w| {
        &w[..nb.len()] == nb
            && matches!(
                w[nb.len()],
                b' ' | b'\n' | b'\r' | b'\t' | b'/' | b'<' | b'[' | b'('
            )
    })
}

#[tokio::test]
async fn test_round2_split_zip_inherits_resources_without_dangling_refs() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    let src_pdf = make_inherited_resources_pdf();
    let resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/split-zip"))
        .multipart(pdf_form("inherited.pdf", src_pdf).text("chunk_size", "1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp["success"], true, "split-zip failed: {resp}");
    let zip_bytes = dl_converted(&client, &base, resp["filename"].as_str().unwrap()).await;

    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).unwrap();
    assert_eq!(archive.len(), 3, "expected 3 single-page split PDFs");

    let mut first_chunk = Vec::new();
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).unwrap();
        let mut chunk = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut chunk).unwrap();
        let doc = lopdf::Document::load_mem(&chunk).expect("chunk PDF must parse cleanly");
        let pages = doc.get_pages();
        assert_eq!(pages.len(), 1);
        let pid = *pages.values().next().unwrap();
        let pdict = doc.get_dictionary(pid).unwrap();

        // Inherited CropBox materialized onto chunk page.
        assert!(pdict.has(b"CropBox"), "expected inherited /CropBox on chunk page {idx}");
        // Zero dangling indirect references anywhere reachable from the chunk page.
        let mut seen = std::collections::HashSet::new();
        assert_no_dangling_refs(&doc, &lopdf::Object::Dictionary(pdict.clone()), &mut seen);

        // Verify `/Resources -> /Font -> /F1` and its nested `/Encoding` ref both exist.
        let res = pdict.get(b"Resources").unwrap().as_dict().unwrap();
        let fonts = res.get(b"Font").unwrap().as_dict().unwrap();
        let f1_id = fonts.get(b"F1").unwrap().as_reference().unwrap();
        let f1 = doc.get_dictionary(f1_id).unwrap();
        assert_eq!(f1.get(b"BaseFont").unwrap().as_name().unwrap(), b"Helvetica");
        let enc_id = f1.get(b"Encoding").unwrap().as_reference().unwrap();
        let enc = doc.get_dictionary(enc_id).unwrap();
        assert_eq!(enc.get(b"BaseEncoding").unwrap().as_name().unwrap(), b"WinAnsiEncoding");

        if idx == 0 {
            first_chunk = chunk;
        }
    }

    // Confirm real PDFium finds text rendered via the inherited font inside chunk 1.
    let srch: serde_json::Value = client
        .post(format!("{base}/api/pdf/search"))
        .multipart(pdf_form("chunk1.pdf", first_chunk).text("query", "INHERITED FONT PAGE 1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!srch["matches"].as_array().unwrap().is_empty(), "expected PDFium search hit: {srch}");

    handle.abort();
}

#[tokio::test]
async fn test_round2_cert_sign_strips_xref_stream_keys_and_encrypt() {
    let (base, _tmp, _hooks, handle) = common::spawn_test_server().await;
    let client = reqwest::Client::new();

    // 1. Sign a PDF 1.5 with an xref stream, /Info, /ID, and Catalog /Outlines.
    let xref_pdf = make_xref_stream_pdf();
    let src_doc = lopdf::Document::load_mem(&xref_pdf).expect("source xref-stream PDF must parse");
    assert!(src_doc.trailer.has(b"Info"));
    assert!(src_doc.trailer.has(b"ID"));
    assert!(src_doc.catalog().unwrap().has(b"Outlines"));
    // Sanity check that lopdf actually retained xref-stream keys in `doc.trailer`.
    assert!(
        src_doc.trailer.has(b"W") || src_doc.trailer.has(b"Type") || src_doc.trailer.has(b"Filter"),
        "expected source xref-stream trailer keys to be present in lopdf trailer: {:?}",
        src_doc.trailer
    );

    let sign_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/sign"))
        .multipart(pdf_form("xref.pdf", xref_pdf).text("signer_name", "XRef Signer"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sign_resp["success"], true, "cert/sign failed: {sign_resp}");
    let signed_bytes = dl_converted(&client, &base, sign_resp["filename"].as_str().unwrap()).await;

    let raw_trailer = extract_last_classic_trailer_bytes(&signed_bytes);
    for forbidden in ["Type", "W", "Index", "Filter", "DecodeParms", "Length", "XRefStm", "Encrypt"] {
        assert!(
            !has_pdf_dict_key(raw_trailer, forbidden),
            "classic incremental trailer must NOT contain /{forbidden}: {}",
            String::from_utf8_lossy(raw_trailer)
        );
    }
    for required in ["Size", "Root", "Prev", "Info", "ID"] {
        assert!(
            has_pdf_dict_key(raw_trailer, required),
            "classic incremental trailer must preserve /{required}: {}",
            String::from_utf8_lossy(raw_trailer)
        );
    }

    let signed_doc = lopdf::Document::load_mem(&signed_bytes).expect("signed PDF must load cleanly");
    assert!(signed_doc.catalog().unwrap().has(b"Outlines"), "Catalog /Outlines must be preserved");
    let info_id = signed_doc.trailer.get(b"Info").unwrap().as_reference().unwrap();
    let info_dict = signed_doc.get_dictionary(info_id).unwrap();
    assert_eq!(
        info_dict.get(b"Title").unwrap().as_str().unwrap(),
        b"XRef Stream Title"
    );

    let insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/inspect"))
        .multipart(pdf_form("xref_signed.pdf", signed_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(insp["count"], 1);
    assert_eq!(insp["signatures"][0]["intact"], true, "cert/inspect failed: {insp}");

    // 2. Sign an unlocked AES-256 encrypted PDF -> /Encrypt must be absent in incremental trailer.
    let plain = common::make_text_pdf(&["ENCRYPTED SIGN ME"]);
    let enc_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/security-meta"))
        .multipart(pdf_form("plain.pdf", plain).text("new_password", "sigpw"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let enc_bytes = dl_converted(&client, &base, enc_resp["filename"].as_str().unwrap()).await;

    let enc_sign_resp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/sign"))
        .multipart(
            pdf_form("enc.pdf", enc_bytes)
                .text("password", "sigpw")
                .text("signer_name", "Unlocked Signer"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(enc_sign_resp["success"], true, "encrypted cert/sign failed: {enc_sign_resp}");
    let enc_signed_bytes = dl_converted(&client, &base, enc_sign_resp["filename"].as_str().unwrap()).await;
    let enc_raw_trailer = extract_last_classic_trailer_bytes(&enc_signed_bytes);
    assert!(
        !has_pdf_dict_key(enc_raw_trailer, "Encrypt"),
        "signed unlocked PDF must NOT retain /Encrypt: {}",
        String::from_utf8_lossy(enc_raw_trailer)
    );
    let enc_insp: serde_json::Value = client
        .post(format!("{base}/api/pdf/cert/inspect"))
        .multipart(pdf_form("enc_signed.pdf", enc_signed_bytes))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(enc_insp["count"], 1);
    assert_eq!(enc_insp["signatures"][0]["intact"], true, "encrypted cert/inspect failed: {enc_insp}");

    handle.abort();
}
