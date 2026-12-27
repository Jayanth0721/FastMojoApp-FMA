//! PDF Studio core engine backed by Apache-2.0 C++ PDFium (`pdfium-render` dynamic load),
//! pure-Rust `lopdf` image-to-PDF assembly, bounded multipart parsing, and optional Kotlin
//! Google ML Kit OCR bridge (`PdfOcrHook`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use axum::extract::{Multipart, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::{ColorType, DynamicImage, GenericImageView, ImageEncoder, RgbImage};
use lopdf::{dictionary, Document, Object, Stream};
use pdfium_render::prelude::*;
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::config::{safe_filename, safe_resolve};
use crate::convert_docs_media::decode_image_bounded;
use crate::system::{config_temp_path, AppState};

/// Maximum cumulative multipart payload accepted by `/api/pdf/*` endpoints (100 MiB).
pub(crate) const MAX_PDF_UPLOAD_BYTES: usize = 100 * 1024 * 1024;
const MAX_PDF_TEXT_FIELD_BYTES: usize = 4 * 1024 * 1024;
const MAX_PDF_FIELDS: usize = 64;
const MAX_PDF_MULTI_FILES: usize = 64;
const MAX_OCR_PAGES: usize = 50;
const MAX_SCAN_IMAGE_DIM: u32 = 4_096;
const PDFIUM_QUEUE_CAPACITY: usize = 8;
const MAX_THUMB_BASE64_CHARS: usize = 200_000;
const MAX_RENDER_SIDE_PX: u32 = 2_400;
const MAX_COMPARE_SIDE_PX: u32 = 480;
const THUMB_SCALE: f32 = 0.28;
const COMPARE_SCALE: f32 = 0.72;

/// Optional on-device OCR callback registered via JNI (`CoreBridge.runOfflineOcr`).
pub type PdfOcrHook = Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

type PdfiumJob = Box<dyn FnOnce(Result<&Pdfium, &str>) + Send>;

static PDFIUM_WORKER: OnceLock<Result<Mutex<mpsc::SyncSender<PdfiumJob>>, String>> = OnceLock::new();
static PDF_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Parsed multipart form payload for PDF Studio routes.
pub(crate) struct ParsedPdfForm {
    pub(crate) fields: HashMap<String, String>,
    pub(crate) single_files: HashMap<String, (String, Vec<u8>)>,
    pub(crate) multi_files: Vec<(String, Vec<u8>)>,
}

impl ParsedPdfForm {
    pub(crate) fn field(&self, name: &str) -> &str {
        self.fields.get(name).map(String::as_str).unwrap_or("")
    }

    pub(crate) fn field_bool(&self, name: &str, default: bool) -> bool {
        match self.fields.get(name) {
            Some(v) => matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes" | "on"
            ),
            None => default,
        }
    }

    pub(crate) fn field_i64(&self, name: &str, default: i64) -> i64 {
        self.fields
            .get(name)
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(default)
    }

    pub(crate) fn field_f64(&self, name: &str, default: f64) -> f64 {
        self.fields
            .get(name)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    }

    pub(crate) fn take_file(&mut self, field: &str) -> Option<(String, Vec<u8>)> {
        self.single_files.remove(field)
    }
}

/// Workspace-scoped temporary file guard (always staged inside `config_home`, never OS temp dir).
pub(crate) struct PdfTempGuard {
    pub(crate) path: PathBuf,
}

impl PdfTempGuard {
    pub(crate) fn new(config_home: &Path, prefix: &str, ext: &str) -> Result<Self, String> {
        fs::create_dir_all(config_home)
            .map_err(|e| format!("Failed creating config temp dir: {e}"))?;
        let seq = PDF_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let safe_ext: String = ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let suffix = if safe_ext.is_empty() { "tmp" } else { &safe_ext };
        Ok(Self {
            path: config_temp_path(config_home, prefix, seq, suffix),
        })
    }
}

impl Drop for PdfTempGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Parses a bounded `multipart/form-data` request for `/api/pdf/*`, rejecting duplicate
/// single-file keys (`file`, `image`, `file_a`, `file_b`, `pfx_file`) and enforcing `MAX_PDF_UPLOAD_BYTES`.
pub(crate) async fn parse_pdf_multipart(
    mut multipart: Multipart,
    single_file_keys: &[&str],
    allow_multi_files: bool,
) -> Result<ParsedPdfForm, (StatusCode, String)> {
    let mut fields = HashMap::new();
    let mut single_files: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    let mut multi_files: Vec<(String, Vec<u8>)> = Vec::new();
    let single_set: HashSet<&str> = single_file_keys.iter().copied().collect();
    let mut total_bytes: usize = 0;

    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("Malformed multipart payload: {e}"),
                ))
            }
        };
        let name = field.name().unwrap_or("").to_string();
        let file_name = field.file_name().map(str::to_string);

        let is_single_file = single_set.contains(name.as_str());
        let is_multi_file = allow_multi_files && name == "files";

        if is_single_file || is_multi_file {
            if is_single_file && single_files.contains_key(&name) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("Duplicate '{name}' file field is not allowed."),
                ));
            }
            let mut buf = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("Failed reading upload: {e}")))?
            {
                total_bytes = total_bytes.saturating_add(chunk.len());
                if total_bytes > MAX_PDF_UPLOAD_BYTES {
                    return Err((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "PDF upload exceeds maximum allowed size (100 MiB).".to_string(),
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            let default_name = if name == "image" {
                "stamp.png"
            } else {
                "document.pdf"
            };
            let fname = file_name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| default_name.to_string());
            if is_single_file {
                single_files.insert(name, (fname, buf));
            } else {
                if multi_files.len() >= MAX_PDF_MULTI_FILES {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!("Too many uploaded files (max {MAX_PDF_MULTI_FILES})."),
                    ));
                }
                multi_files.push((fname, buf));
            }
        } else {
            if !fields.contains_key(&name) && fields.len() >= MAX_PDF_FIELDS {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("Too many form fields (max {MAX_PDF_FIELDS})."),
                ));
            }
            let mut buf = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("Failed reading form field: {e}")))?
            {
                total_bytes = total_bytes.saturating_add(chunk.len());
                if total_bytes > MAX_PDF_UPLOAD_BYTES || buf.len().saturating_add(chunk.len()) > MAX_PDF_TEXT_FIELD_BYTES {
                    return Err((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "Form field exceeds maximum allowed size.".to_string(),
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            let value = String::from_utf8_lossy(&buf).into_owned();
            fields.insert(name, value);
        }
    }

    Ok(ParsedPdfForm {
        fields,
        single_files,
        multi_files,
    })
}

/// Validates and resolves an output filename strictly inside `converted_dir`,
/// blocking hidden names (`.foo`), path separators, and parent traversal (`..`).
pub(crate) fn safe_output_path(
    converted_dir: &Path,
    output_name: &str,
    default_stem: &str,
    ext: &str,
) -> Result<(String, PathBuf), String> {
    fs::create_dir_all(converted_dir)
        .map_err(|e| format!("Failed creating converted directory: {e}"))?;

    let raw_choice = if output_name.trim().is_empty() {
        default_stem
    } else {
        output_name.trim()
    };
    let clean = safe_filename(raw_choice).map_err(|_| "Invalid output filename.".to_string())?;
    if clean.starts_with('.') {
        return Err("Hidden output filenames are not allowed.".to_string());
    }
    let stem = Path::new(&clean)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('.'))
        .unwrap_or(default_stem);

    let clean_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let filename = format!("{stem}.{clean_ext}");
    let checked = safe_filename(&filename).map_err(|_| "Invalid output filename.".to_string())?;
    let dest = safe_resolve(converted_dir, &checked)
        .map_err(|_| "Output path escapes converted directory.".to_string())?;
    Ok((checked, dest))
}

/// Extracts a safe stem from an uploaded filename (fallback `"document"`).
pub(crate) fn safe_source_stem(source_name: &str, fallback: &str) -> String {
    let base = source_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(fallback)
        .trim();
    if let Ok(clean) = safe_filename(base) {
        if !clean.starts_with('.') {
            if let Some(stem) = Path::new(&clean).file_stem().and_then(|s| s.to_str()) {
                let s = stem.trim();
                if !s.is_empty() && !s.starts_with('.') {
                    return s.to_string();
                }
            }
        }
    }
    fallback.to_string()
}

/// Returns a JSON error envelope (`{"success": false, "error": "..."}`) with HTTP 200
/// matching desktop FastAPI `backend/routers/pdf.py`.
pub(crate) fn pdf_err_json(msg: impl Into<String>) -> Response {
    Json(json!({
        "success": false,
        "error": msg.into(),
    }))
    .into_response()
}

/// Returns `(converted_dir, config_home, ocr_hook)` from `AppState`.
pub(crate) fn pdf_state_ctx(state: &AppState) -> Result<(PathBuf, PathBuf, Option<PdfOcrHook>), String> {
    let dirs = state
        .inner
        .dirs
        .read()
        .map_err(|_| "Workspace lock poisoned".to_string())?;
    let hook = state
        .inner
        .pdf_ocr_hook
        .read()
        .map_err(|_| "OCR hook lock poisoned".to_string())?
        .clone();
    Ok((dirs.converted.clone(), dirs.config_home.clone(), hook))
}

/// Parses hex colors like `#dc2626` or `dc2626` into `(r, g, b)` floats in `[0.0, 1.0]`.
pub(crate) fn parse_hex_color(raw: &str, fallback: (f64, f64, f64)) -> (f64, f64, f64) {
    let s = raw.trim().trim_start_matches('#');
    if s.len() != 6 {
        return fallback;
    }
    let Ok(r) = u8::from_str_radix(&s[0..2], 16) else {
        return fallback;
    };
    let Ok(g) = u8::from_str_radix(&s[2..4], 16) else {
        return fallback;
    };
    let Ok(b) = u8::from_str_radix(&s[4..6], 16) else {
        return fallback;
    };
    (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
}

/// Escapes text for PDF literal strings `(...)` (ASCII/Latin-1 safe).
pub(crate) fn pdf_escape_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        let b = if (ch as u32) <= 0xFF {
            ch as u8
        } else {
            b'?'
        };
        match b {
            b'\\' => out.push_str("\\\\"),
            b'(' => out.push_str("\\("),
            b')' => out.push_str("\\)"),
            b'\r' => out.push_str("\\r"),
            b'\n' => out.push_str("\\n"),
            0x20..=0x7E => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out
}

fn pdfium_candidate_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let lib_name = if cfg!(windows) {
        "pdfium.dll"
    } else if cfg!(target_os = "macos") {
        "libpdfium.dylib"
    } else {
        "libpdfium.so"
    };

    if let Ok(explicit) = std::env::var("PDFIUM_PATH") {
        let p = PathBuf::from(explicit.trim());
        if !p.as_os_str().is_empty() {
            if p.is_file() {
                out.push(p);
            } else if p.is_dir() {
                out.push(p.join(lib_name));
                out.push(p.join("bin").join(lib_name));
                out.push(p.join("lib").join(lib_name));
            }
        }
    }

    if let Ok(native_dir) = std::env::var("FASTMOJO_NATIVE_LIB_DIR") {
        let p = PathBuf::from(native_dir.trim());
        if !p.as_os_str().is_empty() {
            out.push(p.join(lib_name));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join(lib_name));
            out.push(dir.join("bin").join(lib_name));
            out.push(dir.join("lib").join(lib_name));
        }
    }

    for base in [
        PathBuf::from("."),
        PathBuf::from(".."),
        PathBuf::from("../.."),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."),
    ] {
        out.push(base.join(".tools/pdfium/bin").join(lib_name));
        out.push(base.join(".tools/pdfium/lib").join(lib_name));
        out.push(base.join(".tools/pdfium").join(lib_name));
    }

    out
}

fn load_pdfium_instance() -> Result<Pdfium, String> {
    let mut tried = Vec::new();
    for cand in pdfium_candidate_paths() {
        if cand.is_file() {
            match Pdfium::bind_to_library(&cand) {
                Ok(bindings) => return Ok(Pdfium::new(bindings)),
                Err(e) => tried.push(format!("{}: {e}", cand.display())),
            }
        }
    }
    match Pdfium::bind_to_system_library() {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(e) => {
            tried.push(format!("system: {e}"));
            Err(format!(
                "PDFium native library unavailable. Place libpdfium.so/pdfium.dll in .tools/pdfium or set PDFIUM_PATH. Attempts: {}",
                tried.join("; ")
            ))
        }
    }
}

/// Executes a closure on a single dedicated PDFium OS worker thread.
/// Guarantees zero `unsafe`, strict PDFium thread affinity, bounded queue depth,
/// serialized access, and `catch_unwind` recovery so a panic never kills the worker.
pub(crate) fn with_pdfium<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Pdfium) -> Result<T, String> + Send + 'static,
{
    let worker = PDFIUM_WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<PdfiumJob>(PDFIUM_QUEUE_CAPACITY);
        std::thread::Builder::new()
            .name("fastmojo-pdfium".to_string())
            .spawn(move || {
                let mut instance: Option<Pdfium> = None;
                while let Ok(job) = rx.recv() {
                    let arg: Result<&Pdfium, String> = match instance.as_ref() {
                        Some(p) => Ok(p),
                        None => match load_pdfium_instance() {
                            Ok(loaded) => {
                                instance = Some(loaded);
                                Ok(instance.as_ref().expect("just set"))
                            }
                            Err(e) => Err(e),
                        },
                    };
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match arg {
                        Ok(p) => job(Ok(p)),
                        Err(ref e) => job(Err(e.as_str())),
                    }));
                }
            })
            .map_err(|e| format!("Failed spawning PDFium worker thread: {e}"))?;
        Ok(Mutex::new(tx))
    });

    let sender_mutex = worker.as_ref().map_err(Clone::clone)?;
    let (res_tx, res_rx) = mpsc::sync_channel::<Result<T, String>>(1);
    let job: PdfiumJob = Box::new(move |inst| {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match inst {
            Ok(pdfium) => f(pdfium),
            Err(err) => Err(err.to_string()),
        }))
        .unwrap_or_else(|_| Err("PDFium worker recovered from an internal panic.".to_string()));
        let _ = res_tx.send(out);
    });
    {
        let tx = sender_mutex
            .lock()
            .map_err(|_| "PDFium worker mutex poisoned".to_string())?;
        tx.send(job)
            .map_err(|_| "PDFium worker thread stopped unexpectedly".to_string())?;
    }
    res_rx
        .recv()
        .map_err(|_| "PDFium worker thread dropped response".to_string())?
}

fn is_password_error(err: &PdfiumError) -> bool {
    matches!(
        err,
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)
    )
}

fn open_pdfium_doc<'a>(
    pdfium: &'a Pdfium,
    pdf_bytes: &'a [u8],
    password: &str,
) -> Result<PdfDocument<'a>, PdfiumError> {
    let pwd = if password.is_empty() {
        None
    } else {
        Some(password)
    };
    pdfium.load_pdf_from_byte_slice(pdf_bytes, pwd)
}

fn check_lopdf_encrypted(pdf_bytes: &[u8]) -> bool {
    lopdf::Document::load_mem(pdf_bytes)
        .map(|d| d.is_encrypted())
        .unwrap_or(false)
}

fn collapse_ws(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.len() >= limit {
            break;
        }
    }
    out.chars().take(limit).collect()
}

fn round1(v: f32) -> f64 {
    ((v as f64) * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn rotation_degrees(page: &PdfPage<'_>) -> i32 {
    match page.rotation() {
        Ok(PdfPageRenderRotation::Degrees90) => 90,
        Ok(PdfPageRenderRotation::Degrees180) => 180,
        Ok(PdfPageRenderRotation::Degrees270) => 270,
        _ => 0,
    }
}

fn encode_rgb_png_bytes(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity((width as usize).saturating_mul(height as usize) / 4 + 256);
    let encoder = PngEncoder::new_with_quality(
        Cursor::new(&mut buf),
        CompressionType::Fast,
        PngFilterType::Sub,
    );
    encoder
        .write_image(rgb, width, height, ColorType::Rgb8.into())
        .map_err(|e| format!("PNG encoding failed: {e}"))?;
    Ok(buf)
}

fn render_page_rgb(
    page: &PdfPage<'_>,
    scale: f32,
    max_side_px: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let pw = page.width().value.max(1.0);
    let ph = page.height().value.max(1.0);
    let mut target_w = (pw * scale).round().max(1.0);
    let mut target_h = (ph * scale).round().max(1.0);
    let max_dim = target_w.max(target_h);
    if max_dim > max_side_px as f32 {
        let ratio = max_side_px as f32 / max_dim;
        target_w = (target_w * ratio).round().max(1.0);
        target_h = (target_h * ratio).round().max(1.0);
    }

    let cfg = PdfRenderConfig::new()
        .set_target_width(target_w as i32)
        .set_maximum_height(target_h as i32)
        .set_format(PdfBitmapFormat::BGRA);
    let bitmap = page
        .render_with_config(&cfg)
        .map_err(|e| format!("PDFium render failed: {e}"))?;
    let img = bitmap.as_image().to_rgb8();
    Ok((img.width(), img.height(), img.into_raw()))
}

fn render_page_png_data_url(
    page: &PdfPage<'_>,
    scale: f32,
    max_side_px: u32,
    max_b64_chars: Option<usize>,
) -> Result<(Vec<u8>, String), String> {
    let mut cur_scale = scale;
    let mut cur_max = max_side_px;
    for attempt in 0..3 {
        let (w, h, rgb) = render_page_rgb(page, cur_scale, cur_max)?;
        let png = encode_rgb_png_bytes(w, h, &rgb)?;
        let b64 = BASE64_STD.encode(&png);
        let data_url = format!("data:image/png;base64,{b64}");
        if let Some(cap) = max_b64_chars {
            if data_url.len() > cap && attempt < 2 {
                cur_scale *= 0.65;
                cur_max = ((cur_max as f32) * 0.65).max(96.0) as u32;
                continue;
            }
        }
        return Ok((png, data_url));
    }
    Err("Failed encoding thumbnail within memory budget.".to_string())
}

fn metadata_str(doc: &PdfDocument<'_>, tag: PdfDocumentMetadataTagType) -> String {
    doc.metadata()
        .get(tag)
        .map(|t| t.value().trim().to_string())
        .unwrap_or_default()
}

fn collect_bookmarks(bm: Option<PdfBookmark<'_>>, level: i32, out: &mut Vec<Value>) {
    if level > 16 || out.len() >= 500 {
        return;
    }
    let mut cur = bm;
    while let Some(node) = cur {
        if out.len() >= 500 {
            break;
        }
        let title = node.title().unwrap_or_default();
        let pg = node
            .destination()
            .and_then(|d| d.page_index().ok())
            .map(|i| i as usize + 1)
            .unwrap_or(1);
        if !title.is_empty() {
            out.push(json!({
                "level": level,
                "title": title,
                "page": pg,
            }));
        }
        if let Some(child) = node.first_child() {
            collect_bookmarks(Some(child), level + 1, out);
        }
        cur = node.next_sibling();
    }
}

pub(crate) fn inspect_pdf_bytes(pdf_bytes: Vec<u8>, password: String) -> Value {
    let lopdf_enc = check_lopdf_encrypted(&pdf_bytes);
    let res = with_pdfium(move |pdfium| {
        let doc = match open_pdfium_doc(pdfium, &pdf_bytes, &password) {
            Ok(d) => d,
            Err(e) if is_password_error(&e) => {
                return Ok(json!({
                    "success": true,
                    "page_count": 0,
                    "pages": [],
                    "encrypted": true,
                    "title": "",
                    "author": "",
                    "subject": "",
                    "toc": [],
                    "error": "Password required to inspect encrypted pages.",
                }));
            }
            Err(e) => return Err(format!("Invalid or corrupt PDF: {e}")),
        };

        let is_enc = lopdf_enc || !password.is_empty();
        let page_count = doc.pages().len() as usize;
        let mut pages = Vec::with_capacity(page_count);
        for idx in 0..page_count {
            let Ok(page) = doc.pages().get(idx as u16) else {
                continue;
            };
            let preview = page
                .text()
                .ok()
                .map(|t| collapse_ws(&t.all(), 140))
                .unwrap_or_default();
            pages.push(json!({
                "page": idx + 1,
                "width": round1(page.width().value),
                "height": round1(page.height().value),
                "rotation": rotation_degrees(&page),
                "preview": preview,
            }));
        }

        let mut toc = Vec::new();
        collect_bookmarks(doc.bookmarks().root(), 1, &mut toc);

        Ok(json!({
            "success": true,
            "page_count": pages.len(),
            "pages": pages,
            "encrypted": is_enc,
            "title": metadata_str(&doc, PdfDocumentMetadataTagType::Title),
            "author": metadata_str(&doc, PdfDocumentMetadataTagType::Author),
            "subject": metadata_str(&doc, PdfDocumentMetadataTagType::Subject),
            "toc": toc,
        }))
    });

    match res {
        Ok(v) => v,
        Err(e) => json!({ "success": false, "error": e }),
    }
}

pub(crate) fn render_page_bytes(pdf_bytes: Vec<u8>, page_num: i64, zoom: f64, password: String) -> Value {
    let res = with_pdfium(move |pdfium| {
        let doc = open_pdfium_doc(pdfium, &pdf_bytes, &password).map_err(|e| {
            if is_password_error(&e) {
                "PDF is password-protected or password is invalid.".to_string()
            } else {
                format!("Invalid or corrupt PDF: {e}")
            }
        })?;
        let total = doc.pages().len() as usize;
        if total == 0 {
            return Err("PDF contains zero pages.".to_string());
        }
        let idx = page_num.saturating_sub(1).clamp(0, total as i64 - 1) as usize;
        let scale = zoom.clamp(0.25, 3.0) as f32;
        let page = doc
            .pages()
            .get(idx as u16)
            .map_err(|e| format!("Failed loading page {}: {e}", idx + 1))?;
        let (_raw, data_url) = render_page_png_data_url(&page, scale, MAX_RENDER_SIDE_PX, None)?;
        Ok(json!({
            "success": true,
            "page": idx + 1,
            "page_count": total,
            "width": round1(page.width().value),
            "height": round1(page.height().value),
            "image": data_url,
        }))
    });
    match res {
        Ok(v) => v,
        Err(e) => json!({ "success": false, "error": e }),
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct FsPdfInfoQuery {
    pub path: String,
}

#[derive(Debug, serde::Deserialize)]
pub struct FsPdfPageQuery {
    pub path: String,
    pub page: Option<usize>,
    pub scale: Option<f64>,
}

/// `GET /api/fs/pdf-info?path=...`: returns `{ page_count }` without uploading PDF bytes.
pub async fn fs_pdf_info(Query(q): Query<FsPdfInfoQuery>) -> Response {
    let path = match crate::fs_manager::validate_fs_path(&q.path) {
        Ok(p) => p,
        Err(st) => return crate::fs_manager::json_error(st, "Invalid path"),
    };
    let res = tokio::task::spawn_blocking(move || -> Result<usize, (StatusCode, String)> {
        let bytes = fs::read(&path)
            .map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot read PDF: {e}")))?;
        with_pdfium(move |pdfium| {
            let doc = open_pdfium_doc(pdfium, &bytes, "")
                .map_err(|e| format!("Invalid or corrupt PDF: {e}"))?;
            Ok(doc.pages().len() as usize)
        })
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
    })
    .await;
    match res {
        Ok(Ok(count)) => Json(json!({ "page_count": count })).into_response(),
        Ok(Err((st, msg))) => crate::fs_manager::json_error(st, &msg),
        Err(_) => crate::fs_manager::json_error(StatusCode::INTERNAL_SERVER_ERROR, "PDF info worker failed"),
    }
}

/// `GET /api/fs/pdf-page?path=...&page=1&scale=1.5`: streams one rendered PDF page as raw PNG bytes.
pub async fn fs_pdf_page(Query(q): Query<FsPdfPageQuery>) -> Response {
    let path = match crate::fs_manager::validate_fs_path(&q.path) {
        Ok(p) => p,
        Err(st) => return crate::fs_manager::json_error(st, "Invalid path"),
    };
    let page_num = q.page.unwrap_or(1).max(1);
    let scale = q.scale.unwrap_or(1.5).clamp(0.4, 3.0) as f32;
    let res = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, (StatusCode, String)> {
        let bytes = fs::read(&path)
            .map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot read PDF: {e}")))?;
        with_pdfium(move |pdfium| {
            let doc = open_pdfium_doc(pdfium, &bytes, "")
                .map_err(|e| format!("Invalid or corrupt PDF: {e}"))?;
            let total = doc.pages().len() as usize;
            if total == 0 {
                return Err("PDF contains zero pages.".to_string());
            }
            let idx = (page_num - 1).min(total - 1);
            let page = doc
                .pages()
                .get(idx as u16)
                .map_err(|e| format!("Failed loading page {}: {e}", idx + 1))?;
            let (w, h, rgb) = render_page_rgb(&page, scale, MAX_RENDER_SIDE_PX)?;
            encode_rgb_png_bytes(w, h, &rgb)
        })
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
    })
    .await;
    match res {
        Ok(Ok(png)) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "private, max-age=300"),
            ],
            png,
        )
            .into_response(),
        Ok(Err((st, msg))) => crate::fs_manager::json_error(st, &msg),
        Err(_) => crate::fs_manager::json_error(StatusCode::INTERNAL_SERVER_ERROR, "PDF render worker failed"),
    }
}

pub(crate) fn render_thumbnails_bytes(pdf_bytes: Vec<u8>, max_pages: i64, password: String) -> Value {
    let res = with_pdfium(move |pdfium| {
        let doc = open_pdfium_doc(pdfium, &pdf_bytes, &password).map_err(|e| {
            if is_password_error(&e) {
                "PDF is password-protected or password is invalid.".to_string()
            } else {
                format!("Invalid or corrupt PDF: {e}")
            }
        })?;
        let total = doc.pages().len() as usize;
        let limit = total.min(max_pages.clamp(1, 200) as usize);
        let mut thumbs = Vec::with_capacity(limit);
        for idx in 0..limit {
            let page = doc
                .pages()
                .get(idx as u16)
                .map_err(|e| format!("Failed loading page {}: {e}", idx + 1))?;
            let (_raw, data_url) =
                render_page_png_data_url(&page, THUMB_SCALE, 260, Some(MAX_THUMB_BASE64_CHARS))?;
            thumbs.push(json!({
                "page": idx + 1,
                "image": data_url,
            }));
        }
        Ok(json!({
            "success": true,
            "page_count": total,
            "thumbnails": thumbs,
        }))
    });
    match res {
        Ok(v) => v,
        Err(e) => json!({ "success": false, "error": e }),
    }
}

pub(crate) fn search_pdf_bytes(pdf_bytes: Vec<u8>, query: String, password: String) -> Value {
    let cleaned = query.trim().to_string();
    if cleaned.is_empty() {
        return json!({
            "success": true,
            "query": "",
            "matches": [],
        });
    }
    let max_hits = 60usize;
    let q_lower = cleaned.to_ascii_lowercase();

    let res = with_pdfium(move |pdfium| {
        let doc = open_pdfium_doc(pdfium, &pdf_bytes, &password).map_err(|e| {
            if is_password_error(&e) {
                "PDF is password-protected or password is invalid.".to_string()
            } else {
                format!("Invalid or corrupt PDF: {e}")
            }
        })?;
        let total = doc.pages().len() as usize;
        let mut matches = Vec::new();
        let search_opts = PdfSearchOptions::new().match_case(false);

        for idx in 0..total {
            if matches.len() >= max_hits {
                break;
            }
            let Ok(page) = doc.pages().get(idx as u16) else {
                continue;
            };
            // PDFium text segment bounds are in unrotated page user space; transform via
            // CropBox/MediaBox origin and page rotation so highlights match visual display.
            let rot = rotation_degrees(&page);
            let bounds_box = page
                .boundaries()
                .crop()
                .or_else(|_| page.boundaries().media())
                .map(|b| b.bounds)
                .ok();
            let (bx0, by0, bw, bh) = if let Some(b) = bounds_box {
                let x0 = (b.left().value as f64).min(b.right().value as f64);
                let y0 = (b.bottom().value as f64).min(b.top().value as f64);
                let x1 = (b.left().value as f64).max(b.right().value as f64);
                let y1 = (b.bottom().value as f64).max(b.top().value as f64);
                (x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
            } else {
                let pw_raw = page.width().value.max(1.0) as f64;
                let ph_raw = page.height().value.max(1.0) as f64;
                if rot == 90 || rot == 270 {
                    (0.0, 0.0, ph_raw, pw_raw)
                } else {
                    (0.0, 0.0, pw_raw, ph_raw)
                }
            };
            let (dw, dh) = if rot == 90 || rot == 270 {
                (bh, bw)
            } else {
                (bw, bh)
            };
            let Ok(text_page) = page.text() else {
                continue;
            };
            let full_text = collapse_ws(&text_page.all(), 8192);
            let snippet = build_snippet(&full_text, &q_lower, cleaned.len());

            if let Ok(search) = text_page.search(&cleaned, &search_opts) {
                for segments in search.iter(PdfSearchDirection::SearchForward) {
                    if matches.len() >= max_hits {
                        break;
                    }
                    let mut x0 = f64::INFINITY;
                    let mut y0_top = f64::INFINITY;
                    let mut x1 = f64::NEG_INFINITY;
                    let mut y1_top = f64::NEG_INFINITY;
                    let mut seg_text = String::new();
                    for seg in segments.iter() {
                        let r = seg.bounds();
                        let l = r.left().value as f64;
                        let ri = r.right().value as f64;
                        let b = r.bottom().value as f64;
                        let t = r.top().value as f64;
                        for (ux, uy) in [(l, b), (ri, b), (l, t), (ri, t)] {
                            let u = ux - bx0;
                            let v = uy - by0;
                            let (dx, dy_top) = match rot {
                                90 => (v, u),
                                180 => (bw - u, v),
                                270 => (bh - v, bw - u),
                                _ => (u, bh - v),
                            };
                            x0 = x0.min(dx);
                            x1 = x1.max(dx);
                            y0_top = y0_top.min(dy_top);
                            y1_top = y1_top.max(dy_top);
                        }
                        if seg_text.is_empty() {
                            seg_text = seg.text();
                        }
                    }
                    if x0.is_finite() && x1.is_finite() {
                        matches.push(json!({
                            "page": idx + 1,
                            "x_pct": round2((x0 / dw).clamp(0.0, 1.0) * 100.0),
                            "y_pct": round2((y0_top / dh).clamp(0.0, 1.0) * 100.0),
                            "w_pct": round2(((x1 - x0).max(0.0) / dw).clamp(0.0, 1.0) * 100.0),
                            "h_pct": round2(((y1_top - y0_top).max(0.0) / dh).clamp(0.0, 1.0) * 100.0),
                            "snippet": if snippet.is_empty() { seg_text } else { snippet.clone() },
                        }));
                    }
                }
            };
        }
        Ok(json!({
            "success": true,
            "query": cleaned,
            "matches": matches,
        }))
    });

    match res {
        Ok(v) => v,
        Err(e) => json!({ "success": false, "error": e }),
    }
}

fn build_snippet(page_text: &str, q_lower: &str, q_len: usize) -> String {
    let lower = page_text.to_ascii_lowercase();
    if let Some(pos) = lower.find(q_lower) {
        let lo = page_text
            .char_indices()
            .map(|(i, _)| i)
            .rev()
            .find(|&i| i <= pos.saturating_sub(24))
            .unwrap_or(0);
        let hi_target = pos.saturating_add(q_len).saturating_add(36);
        let hi = page_text
            .char_indices()
            .map(|(i, _)| i)
            .find(|&i| i >= hi_target)
            .unwrap_or(page_text.len());
        page_text[lo..hi].to_string()
    } else {
        page_text.chars().take(64).collect()
    }
}

fn simple_line_diff(left: &[String], right: &[String]) -> (Vec<String>, usize, usize) {
    let n = left.len().min(200);
    let m = right.len().min(200);
    let l = &left[..n];
    let r = &right[..m];

    // Standard LCS diff bounded to 200 lines per page for predictable mobile memory usage.
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if l[i] == r[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut diff_lines = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut i = 0;
    let mut j = 0;
    while i < n || j < m {
        if i < n && j < m && l[i] == r[j] {
            i += 1;
            j += 1;
        } else if i < n && (j == m || dp[i + 1][j] >= dp[i][j + 1]) {
            if diff_lines.len() < 60 {
                diff_lines.push(format!("-{}", l[i]));
            }
            removed += 1;
            i += 1;
        } else {
            if diff_lines.len() < 60 {
                diff_lines.push(format!("+{}", r[j]));
            }
            added += 1;
            j += 1;
        }
    }
    (diff_lines, added, removed)
}

pub(crate) fn compare_pdf_bytes(
    left_bytes: Vec<u8>,
    right_bytes: Vec<u8>,
    left_name: String,
    right_name: String,
    password_a: String,
    password_b: String,
) -> Value {
    let res = with_pdfium(move |pdfium| {
        let doc_a = open_pdfium_doc(pdfium, &left_bytes, &password_a)
            .map_err(|e| format!("Failed opening left PDF: {e}"))?;
        let doc_b = open_pdfium_doc(pdfium, &right_bytes, &password_b)
            .map_err(|e| format!("Failed opening right PDF: {e}"))?;

        let left_count = doc_a.pages().len() as usize;
        let right_count = doc_b.pages().len() as usize;
        let total = left_count.max(right_count).min(20);

        let mut pages_out = Vec::with_capacity(total);
        let mut changed_pages = 0usize;
        let mut identical_pages = 0usize;

        for idx in 0..total {
            let has_a = idx < left_count;
            let has_b = idx < right_count;
            let mut lines_a = Vec::new();
            let mut lines_b = Vec::new();
            let mut png_a = Vec::new();
            let mut png_b = Vec::new();
            let mut img_a = String::new();
            let mut img_b = String::new();

            if has_a {
                let pg = doc_a
                    .pages()
                    .get(idx as u16)
                    .map_err(|e| format!("Left page {}: {e}", idx + 1))?;
                if let Ok(t) = pg.text() {
                    lines_a = t
                        .all()
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                let (raw, url) =
                    render_page_png_data_url(&pg, COMPARE_SCALE, MAX_COMPARE_SIDE_PX, Some(MAX_THUMB_BASE64_CHARS))?;
                png_a = raw;
                img_a = url;
            }
            if has_b {
                let pg = doc_b
                    .pages()
                    .get(idx as u16)
                    .map_err(|e| format!("Right page {}: {e}", idx + 1))?;
                if let Ok(t) = pg.text() {
                    lines_b = t
                        .all()
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                let (raw, url) =
                    render_page_png_data_url(&pg, COMPARE_SCALE, MAX_COMPARE_SIDE_PX, Some(MAX_THUMB_BASE64_CHARS))?;
                png_b = raw;
                img_b = url;
            }

            let (diff_lines, added, removed) = simple_line_diff(&lines_a, &lines_b);
            let visual_diff = png_a != png_b;
            let identical = has_a && has_b && added == 0 && removed == 0 && !visual_diff;
            if identical {
                identical_pages += 1;
            } else {
                changed_pages += 1;
            }

            pages_out.push(json!({
                "page": idx + 1,
                "identical": identical,
                "added": added,
                "removed": removed,
                "diff_lines": diff_lines,
                "left_image": img_a,
                "right_image": img_b,
            }));
        }

        Ok(json!({
            "success": true,
            "left_name": left_name,
            "right_name": right_name,
            "left_pages": left_count,
            "right_pages": right_count,
            "changed_pages": changed_pages,
            "identical_pages": identical_pages,
            "pages": pages_out,
        }))
    });

    match res {
        Ok(v) => v,
        Err(e) => json!({ "success": false, "error": e }),
    }
}

pub(crate) fn cap_image_dim(img: DynamicImage, max_side: u32) -> DynamicImage {
    let (w, h) = img.dimensions();
    let biggest = w.max(h);
    if biggest <= max_side || biggest == 0 {
        return img;
    }
    let scale = max_side as f64 / biggest as f64;
    let nw = ((w as f64 * scale).round() as u32).max(1);
    let nh = ((h as f64 * scale).round() as u32).max(1);
    img.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
}

fn enhance_scan_rgb(img: DynamicImage) -> RgbImage {
    let gray = match img {
        DynamicImage::ImageLuma8(g) => g,
        other => other.into_luma8(),
    };
    let mut hist = [0u64; 256];
    for p in gray.pixels() {
        hist[p[0] as usize] += 1;
    }
    let total = (gray.width() as u64).saturating_mul(gray.height() as u64);
    let low_cut = total / 50; // 2%
    let high_cut = total.saturating_sub(low_cut);

    let mut acc = 0u64;
    let mut lo = 0u8;
    for (i, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= low_cut {
            lo = i as u8;
            break;
        }
    }
    acc = 0;
    let mut hi = 255u8;
    for (i, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= high_cut {
            hi = i as u8;
            break;
        }
    }
    let span = (hi as f32 - lo as f32).max(1.0);
    let (gw, gh) = gray.dimensions();
    let mut out = RgbImage::new(gw, gh);
    for (dst, src) in out.as_chunks_mut::<3>().0.iter_mut().zip(gray.as_raw().iter()) {
        let stretched = ((*src as f32 - lo as f32) / span).clamp(0.0, 1.0);
        // Gentle S-curve contrast boost + slight brightening for photographed paper.
        let boosted = ((stretched - 0.5) * 1.45 + 0.53).clamp(0.0, 1.0);
        let c = (boosted * 255.0).round() as u8;
        dst[0] = c;
        dst[1] = c;
        dst[2] = c;
    }
    out
}

fn flatten_rgb_white(img: DynamicImage) -> RgbImage {
    let rgba = match img {
        DynamicImage::ImageRgb8(rgb) => return rgb,
        DynamicImage::ImageRgba8(a) => a,
        other => other.into_rgba8(),
    };
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    for (dst, src) in out.as_chunks_mut::<3>().0.iter_mut().zip(rgba.as_raw().as_chunks::<4>().0) {
        let a = src[3] as u32;
        let inv = 255 - a;
        dst[0] = ((src[0] as u32 * a + 255 * inv) / 255) as u8;
        dst[1] = ((src[1] as u32 * a + 255 * inv) / 255) as u8;
        dst[2] = ((src[2] as u32 * a + 255 * inv) / 255) as u8;
    }
    out
}

fn page_size_pts(page_size: &str, img_w: u32, img_h: u32) -> (f64, f64) {
    let norm = page_size.trim().to_ascii_lowercase();
    if norm == "letter" {
        return (612.0, 792.0);
    }
    if norm == "auto" || norm == "fit" {
        let max_side = img_w.max(img_h).max(1) as f64;
        let scale = (1200.0 / max_side).min(1.0);
        return (
            (img_w as f64 * scale).max(100.0),
            (img_h as f64 * scale).max(100.0),
        );
    }
    let (w, h) = (595.28, 841.89);
    if img_w > img_h { (h, w) } else { (w, h) }
}

fn encode_jpeg_rgb(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(Cursor::new(&mut out), quality)
        .encode_image(rgb)
        .map_err(|e| format!("JPEG encoding failed: {e}"))?;
    Ok(out)
}

fn build_images_pdf(
    entries: &[(String, Vec<u8>)],
    scan_enhance: bool,
    page_size: &str,
) -> Result<(Vec<u8>, usize), String> {
    if entries.is_empty() {
        return Err("Please provide at least one image file.".to_string());
    }
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::with_capacity(entries.len());

    for (idx, (_name, raw)) in entries.iter().enumerate() {
        let img = cap_image_dim(decode_image_bounded(raw)?, MAX_SCAN_IMAGE_DIM);
        let rgb = if scan_enhance {
            enhance_scan_rgb(img)
        } else {
            flatten_rgb_white(img)
        };
        let (iw, ih) = rgb.dimensions();
        let (pw, ph) = page_size_pts(page_size, iw, ih);
        let norm_sz = page_size.trim().to_ascii_lowercase();
        let margin = if norm_sz == "auto" || norm_sz == "fit" { 0.0 } else { 20.0 };
        let avail_w = (pw - 2.0 * margin).max(10.0);
        let avail_h = (ph - 2.0 * margin).max(10.0);
        let ratio = (avail_w / iw.max(1) as f64).min(avail_h / ih.max(1) as f64);
        let draw_w = iw as f64 * ratio;
        let draw_h = ih as f64 * ratio;
        let x = (pw - draw_w) / 2.0;
        let y = (ph - draw_h) / 2.0;

        let jpeg = encode_jpeg_rgb(&rgb, 90)?;
        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => iw as i64,
                "Height" => ih as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            },
            jpeg,
        ));
        let im_name = format!("Im{}", idx + 1);
        let ops = format!("q {draw_w:.2} 0 0 {draw_h:.2} {x:.2} {y:.2} cm /{im_name} Do Q\n");
        let content_id = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), (pw as f32).into(), (ph as f32).into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! {
                    im_name.as_bytes() => img_id,
                },
            },
            "Contents" => content_id,
        });
        kids.push(page_id.into());
    }

    let page_count = kids.len();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_count as i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.compress();

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Failed writing PDF: {e}"))?;
    Ok((out, page_count))
}

fn invoke_ocr_hook(
    config_home: &Path,
    hook: &Option<PdfOcrHook>,
    png_bytes: &[u8],
) -> Option<String> {
    let hook_fn = hook.as_ref()?;
    let guard = PdfTempGuard::new(config_home, "ocr_stage", "png").ok()?;
    fs::write(&guard.path, png_bytes).ok()?;
    let txt = hook_fn(&guard.path)?;
    let trimmed = txt.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn image_to_png_and_jpeg_for_ocr(raw_img: &[u8]) -> Result<(Vec<u8>, u32, u32, Vec<u8>), String> {
    let img = cap_image_dim(decode_image_bounded(raw_img)?, MAX_SCAN_IMAGE_DIM);
    let (w, h) = img.dimensions();
    let scaled = if w.max(h) < 1000 && w.max(h) > 0 {
        img.resize_exact(
            (w * 2).min(2_400),
            (h * 2).min(2_400),
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let rgb = flatten_rgb_white(scaled);
    let (rw, rh) = rgb.dimensions();
    let png = encode_rgb_png_bytes(rw, rh, rgb.as_raw())?;
    let jpeg = encode_jpeg_rgb(&rgb, 88)?;
    Ok((png, rw, rh, jpeg))
}

type OcrPageImage = (u32, u32, Vec<u8>);
type OcrPageEntry = (String, Option<OcrPageImage>);

fn build_searchable_ocr_pdf(pages: &[OcrPageEntry]) -> Result<Vec<u8>, String> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::with_capacity(pages.len());

    for (idx, (txt, img_opt)) in pages.iter().enumerate() {
        let mut content = String::new();
        let mut xobjects = lopdf::Dictionary::new();
        let (pw, ph) = if let Some((iw, ih, jpeg)) = img_opt {
            let (w, h) = page_size_pts("a4", *iw, *ih);
            // Invisible selectable OCR text layer behind image (`3 Tr`).
            content.push_str("q BT /F1 10 Tf 3 Tr 28 ");
            content.push_str(&format!("{:.2} Td 12 TL\n", h - 44.0));
            for line in txt.lines().take(65) {
                content.push_str(&format!("({}) Tj T*\n", pdf_escape_literal(line)));
            }
            content.push_str("ET Q\n");
            let ratio = ((w - 24.0) / (*iw).max(1) as f64).min((h - 24.0) / (*ih).max(1) as f64);
            let dw = *iw as f64 * ratio;
            let dh = *ih as f64 * ratio;
            let x = (w - dw) / 2.0;
            let y = (h - dh) / 2.0;
            let img_id = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => *iw as i64,
                    "Height" => *ih as i64,
                    "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8,
                    "Filter" => "DCTDecode",
                },
                jpeg.clone(),
            ));
            let im_name = format!("Im{}", idx + 1);
            xobjects.set(im_name.as_bytes(), img_id);
            content.push_str(&format!("q {dw:.2} 0 0 {dh:.2} {x:.2} {y:.2} cm /{im_name} Do Q\n"));
            (w, h)
        } else {
            let (w, h) = (595.28, 841.89);
            content.push_str("BT /F1 11 Tf 36 ");
            content.push_str(&format!("{:.2} Td 15 TL\n", h - 48.0));
            let body = if txt.trim().is_empty() {
                "(No text detected)"
            } else {
                txt.as_str()
            };
            for line in body.lines().take(50) {
                let clipped: String = line.chars().take(95).collect();
                content.push_str(&format!("({}) Tj T*\n", pdf_escape_literal(&clipped)));
            }
            content.push_str("ET\n");
            (w, h)
        };

        let mut resources = dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        };
        if !xobjects.is_empty() {
            resources.set("XObject", Object::Dictionary(xobjects));
        }
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), (pw as f32).into(), (ph as f32).into()],
            "Resources" => resources,
            "Contents" => content_id,
        });
        kids.push(page_id.into());
    }

    let count = kids.len();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count as i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.compress();

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Failed writing OCR PDF: {e}"))?;
    Ok(out)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn write_minimal_docx(path: &Path, pages: &[OcrPageEntry]) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("Failed creating DOCX: {e}"))?;
    let mut zw = ZipWriter::new(BufWriter::new(file));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zw.start_file("[Content_Types].xml", opts)
        .map_err(|e| e.to_string())?;
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
    )
    .map_err(|e| e.to_string())?;

    zw.start_file("_rels/.rels", opts).map_err(|e| e.to_string())?;
    zw.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .map_err(|e| e.to_string())?;

    let mut body = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    );
    for (idx, (txt, _)) in pages.iter().enumerate() {
        if idx > 0 {
            body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        }
        let text = if txt.trim().is_empty() {
            "(No text detected)"
        } else {
            txt.as_str()
        };
        for line in text.lines() {
            if !line.trim().is_empty() {
                body.push_str(&format!(
                    r#"<w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
                    xml_escape(line.trim())
                ));
            }
        }
    }
    body.push_str("<w:sectPr/></w:body></w:document>");

    zw.start_file("word/document.xml", opts)
        .map_err(|e| e.to_string())?;
    zw.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    zw.finish().map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_ocr_core(
    config_home: &Path,
    converted_dir: &Path,
    hook: &Option<PdfOcrHook>,
    source_name: &str,
    content: &[u8],
    output_format: &str,
    output_name: &str,
    password: &str,
) -> Result<Value, String> {
    let ext = Path::new(source_name)
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let fmt = output_format.trim().trim_start_matches('.').to_ascii_lowercase();
    let resolved_fmt = match fmt.as_str() {
        "pdf" => "pdf",
        "docx" => "docx",
        _ => "txt",
    };
    let default_stem = format!("{}_ocr", safe_source_stem(source_name, "ocr"));
    let (out_filename, dest) = safe_output_path(converted_dir, output_name, &default_stem, resolved_fmt)?;

    let mut page_texts: Vec<OcrPageEntry> = Vec::new();
    let mut used_mlkit = false;

    if ext == "pdf" {
        let shared_pdf = Arc::new(content.to_vec());
        let pwd_arc = Arc::new(password.to_string());
        let pdf_for_cnt = Arc::clone(&shared_pdf);
        let pwd_for_cnt = Arc::clone(&pwd_arc);
        let total = with_pdfium(move |pdfium| {
            let doc = open_pdfium_doc(pdfium, &pdf_for_cnt, &pwd_for_cnt)
                .map_err(|e| format!("Failed opening PDF for OCR: {e}"))?;
            Ok(doc.pages().len() as usize)
        })?;
        let capped = total.min(MAX_OCR_PAGES);
        page_texts.reserve(capped);

        for idx in 0..capped {
            // Render/extract one page at a time and release the PDFium worker BEFORE calling ML Kit
            // so slow OCR never stalls concurrent viewer/search/thumbnail requests.
            let pdf_for_pg = Arc::clone(&shared_pdf);
            let pwd_for_pg = Arc::clone(&pwd_arc);
            let (native, rendered) = with_pdfium(move |pdfium| {
                let doc = open_pdfium_doc(pdfium, &pdf_for_pg, &pwd_for_pg)
                    .map_err(|e| format!("Failed opening PDF for OCR: {e}"))?;
                let page = doc
                    .pages()
                    .get(idx as u16)
                    .map_err(|e| format!("Failed loading page {}: {e}", idx + 1))?;
                let native = page
                    .text()
                    .ok()
                    .map(|t| t.all().trim().to_string())
                    .unwrap_or_default();
                if native.len() > 25 {
                    Ok((native, None))
                } else {
                    let (w, h, rgb) = render_page_rgb(&page, 1.5, 1_800)?;
                    let png = encode_rgb_png_bytes(w, h, &rgb)?;
                    let jpeg = if let Some(img) = RgbImage::from_raw(w, h, rgb) {
                        encode_jpeg_rgb(&img, 88)?
                    } else {
                        Vec::new()
                    };
                    Ok((native, Some((w, h, png, jpeg))))
                }
            })?;

            if let Some((w, h, png, jpeg)) = rendered {
                let ocr_txt = invoke_ocr_hook(config_home, hook, &png);
                drop(png);
                if ocr_txt.is_some() {
                    used_mlkit = true;
                }
                let combined = ocr_txt.unwrap_or(native);
                let img_opt = if jpeg.is_empty() { None } else { Some((w, h, jpeg)) };
                page_texts.push((combined, img_opt));
            } else {
                page_texts.push((native, None));
            }
        }
    } else if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "tif" | "gif"
    ) {
        let (png, w, h, jpeg) = image_to_png_and_jpeg_for_ocr(content)?;
        let ocr_txt = invoke_ocr_hook(config_home, hook, &png);
        drop(png);
        if ocr_txt.is_some() {
            used_mlkit = true;
        }
        page_texts.push((ocr_txt.unwrap_or_default(), Some((w, h, jpeg))));
    } else {
        return Err(format!(
            "Unsupported OCR file '.{ext}'. Use PDF, PNG, JPG, WEBP, BMP, or TIFF."
        ));
    }

    let joined: Vec<String> = page_texts
        .iter()
        .enumerate()
        .filter_map(|(i, (txt, _))| {
            let trimmed = txt.trim();
            if trimmed.is_empty() {
                None
            } else if page_texts.len() > 1 {
                Some(format!("--- Page {} ---\n{trimmed}", i + 1))
            } else {
                Some(trimmed.to_string())
            }
        })
        .collect();
    let full_text = if joined.is_empty() {
        "(No text detected)".to_string()
    } else {
        joined.join("\n\n")
    };

    match resolved_fmt {
        "pdf" => {
            let pdf_out = build_searchable_ocr_pdf(&page_texts)?;
            fs::write(&dest, pdf_out).map_err(|e| format!("Failed writing OCR PDF: {e}"))?;
        }
        "docx" => {
            write_minimal_docx(&dest, &page_texts)?;
        }
        _ => {
            fs::write(&dest, full_text.as_bytes())
                .map_err(|e| format!("Failed writing OCR TXT: {e}"))?;
        }
    }

    let engine = if used_mlkit {
        "mlkit"
    } else {
        "host-fallback"
    };
    Ok(json!({
        "success": true,
        "filename": out_filename,
        "text": full_text,
        "pages_processed": page_texts.len(),
        "engine": engine,
    }))
}

// ==========================================
// Axum HTTP Handlers (PDFium & OCR routes)
// ==========================================

/// `POST /api/pdf/inspect`
pub async fn pdf_inspect(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let password = form.field("password").to_string();
    let out = tokio::task::spawn_blocking(move || inspect_pdf_bytes(bytes, password))
        .await
        .unwrap_or_else(|e| json!({ "success": false, "error": format!("Inspect failed: {e}") }));
    Json(out).into_response()
}

/// `POST /api/pdf/render-page`
pub async fn pdf_render_page(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let page_num = form.field_i64("page_num", 1);
    let zoom = form.field_f64("zoom", 1.4);
    let password = form.field("password").to_string();
    let out = tokio::task::spawn_blocking(move || render_page_bytes(bytes, page_num, zoom, password))
        .await
        .unwrap_or_else(|e| json!({ "success": false, "error": format!("Render failed: {e}") }));
    Json(out).into_response()
}

/// `POST /api/pdf/thumbnails`
pub async fn pdf_thumbnails(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let max_pages = form.field_i64("max_pages", 40);
    let password = form.field("password").to_string();
    let out = tokio::task::spawn_blocking(move || render_thumbnails_bytes(bytes, max_pages, password))
        .await
        .unwrap_or_else(|e| json!({ "success": false, "error": format!("Thumbnail render failed: {e}") }));
    Json(out).into_response()
}

/// `POST /api/pdf/search`
pub async fn pdf_search(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let query = form.field("query").to_string();
    let password = form.field("password").to_string();
    let out = tokio::task::spawn_blocking(move || search_pdf_bytes(bytes, query, password))
        .await
        .unwrap_or_else(|e| json!({ "success": false, "error": format!("Search failed: {e}") }));
    Json(out).into_response()
}

/// `POST /api/pdf/compare`
pub async fn pdf_compare(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file_a", "file_b"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((name_a, bytes_a)) = form.take_file("file_a") else {
        return pdf_err_json("Missing 'file_a' PDF upload.");
    };
    let Some((name_b, bytes_b)) = form.take_file("file_b") else {
        return pdf_err_json("Missing 'file_b' PDF upload.");
    };
    let pwd_a = form.field("password_a").to_string();
    let pwd_b = form.field("password_b").to_string();
    let out = tokio::task::spawn_blocking(move || {
        compare_pdf_bytes(bytes_a, bytes_b, name_a, name_b, pwd_a, pwd_b)
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": format!("Compare failed: {e}") }));
    Json(out).into_response()
}

/// `POST /api/pdf/images-to-pdf`
pub async fn pdf_images_to_pdf(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _cfg, _hook) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let form = match parse_pdf_multipart(multipart, &[], true).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    if form.multi_files.is_empty() {
        return pdf_err_json("Please provide at least one image file.");
    }
    let scan_enhance = form.field_bool("scan_enhance", false);
    let page_size = if form.field("page_size").is_empty() {
        "a4".to_string()
    } else {
        form.field("page_size").to_string()
    };
    let output_name = form.field("output_name").to_string();
    let entries = form.multi_files;
    let default_stem = safe_source_stem(&entries[0].0, "Scanned_Document");

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let (pdf_bytes, pages) = build_images_pdf(&entries, scan_enhance, &page_size)?;
        fs::write(&dest, pdf_bytes).map_err(|e| format!("Failed saving PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "pages": pages,
            "scan_enhanced": scan_enhance,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("images-to-pdf failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/ocr`
pub async fn pdf_ocr(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, config_home, hook) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing file upload for OCR.");
    };
    let out_fmt = if form.field("output_format").is_empty() {
        "txt".to_string()
    } else {
        form.field("output_format").to_string()
    };
    let output_name = form.field("output_name").to_string();

    let password = form.field("password").to_string();

    let out = tokio::task::spawn_blocking(move || {
        run_ocr_core(&config_home, &converted_dir, &hook, &src_name, &bytes, &out_fmt, &output_name, &password)
    })
    .await
    .unwrap_or_else(|e| Err(format!("OCR failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

// Re-export IO helper used by `pdf_edit` zip writer.
#[allow(dead_code)]
pub(crate) fn write_bytes_atomic_via_config(
    config_home: &Path,
    dest: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    let guard = PdfTempGuard::new(config_home, "pdf_stage", "tmp")
        .map_err(io::Error::other)?;
    fs::write(&guard.path, bytes)?;
    if fs::rename(&guard.path, dest).is_err() {
        fs::copy(&guard.path, dest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdfium_worker_survives_panic_and_serves_subsequent_jobs() {
        let panicked = with_pdfium(|_| -> Result<(), String> {
            panic!("simulated pdfium panic");
        });
        assert!(panicked.is_err());
        assert!(panicked.unwrap_err().contains("panic"));

        let ok = with_pdfium(|_| Ok(42usize));
        assert_eq!(ok.unwrap(), 42);
    }
}
