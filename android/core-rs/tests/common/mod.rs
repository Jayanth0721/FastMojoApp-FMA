//! Shared test fixture builders for Android core parity & performance suites.

#![allow(dead_code)]

use std::io::{Cursor, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use fastmojo_core::server::build_app;
use fastmojo_core::system::{AppState, KeepAwakeHook};
use tempfile::TempDir;

/// Launches an isolated embedded Axum server on `127.0.0.1:0` with a spy hook for keep-awake calls.
pub async fn spawn_test_server() -> (String, TempDir, Arc<Mutex<Vec<bool>>>, tokio::task::JoinHandle<()>) {
    let dir = TempDir::new().expect("create temp workspace");
    let web_dir = dir.path().join("web");
    std::fs::create_dir_all(web_dir.join("assets")).expect("create web assets dir");
    std::fs::write(
        web_dir.join("index.html"),
        "<!DOCTYPE html><html><body><div id=\"main\">FastMojo</div></body></html>",
    )
    .expect("write index.html");
    std::fs::write(web_dir.join("assets").join("app.css"), "body { color: #fff; }")
        .expect("write app.css");
    std::fs::write(web_dir.join("assets").join("logo.jpeg"), [0xFFu8, 0xD8, 0xFF, 0xE0])
        .expect("write logo.jpeg");

    let hook_events: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let hook_events_ref = hook_events.clone();
    let hook: KeepAwakeHook = Arc::new(move |enabled| {
        if let Ok(mut guard) = hook_events_ref.lock() {
            guard.push(enabled);
        }
    });

    let state = AppState::new(dir.path().to_path_buf(), Some(web_dir), Some(hook))
        .expect("init AppState");
    let app = build_app(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral localhost port");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let make_svc = app.into_make_service_with_connect_info::<SocketAddr>();
        let _ = axum::serve(listener, make_svc).await;
    });

    (format!("http://{}", addr), dir, hook_events, handle)
}

/// Builds a valid RGBA PNG byte vector in pure Rust (zero Python/OS font dependency).
pub fn make_rgba_png(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x % 255) as u8, (y % 255) as u8, 42, 180])
    });
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

/// Builds a minimal valid multi-page PDF with distinct searchable text per page.
pub fn make_text_pdf(pages: &[&str]) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    // 1: Catalog, 2: Pages, 3: Helvetica Font
    objects.push(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec());

    let page_count = pages.len();
    let mut kids = String::new();
    for i in 0..page_count {
        let page_obj_id = 4 + i * 2;
        kids.push_str(&format!("{page_obj_id} 0 R "));
    }
    objects.push(
        format!(
            "2 0 obj\n<< /Type /Pages /Kids [ {kids}] /Count {page_count} >>\nendobj\n"
        )
        .into_bytes(),
    );
    objects.push(
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
    );

    for (i, text) in pages.iter().enumerate() {
        let page_obj_id = 4 + i * 2;
        let content_obj_id = page_obj_id + 1;
        let escaped = text.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
        let stream = format!("BT /F1 18 Tf 72 720 Td ({escaped}) Tj ET");
        objects.push(
            format!(
                "{page_obj_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_obj_id} 0 R >>\nendobj\n"
            )
            .into_bytes(),
        );
        objects.push(
            format!(
                "{content_obj_id} 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
                stream.len()
            )
            .into_bytes(),
        );
    }

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj);
    }
    let xref_start = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_start}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

/// Builds a ZIP byte buffer containing a single filename -> content entry.
pub fn make_zip_bytes(name: &str, data: &[u8]) -> Vec<u8> {
    let buf = Cursor::new(Vec::new());
    let mut zw = zip::ZipWriter::new(buf);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zw.start_file(name, opts).expect("start zip file");
    zw.write_all(data).expect("write zip body");
    zw.finish().expect("finish zip").into_inner()
}
