//! File Studio converters for images, documents/slides, media (FFmpeg), async job queue,
//! and all 9 `/api/convert*` HTTP handlers.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Multipart, Path as AxumPath, Query, State};
use serde::Deserialize;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use flate2::read::ZlibDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::imageops::FilterType;
use image::{ColorType, DynamicImage, ImageFormat, Rgb, RgbImage, RgbaImage};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use serde_json::{json, Map, Value};
use tokio_util::io::ReaderStream;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::config::{safe_filename, safe_resolve};
use crate::convert_data::{
    convert_archive, convert_subtitles, convert_structured_data, create_batch_zip,
    ARCHIVE_EXTENSIONS, ARCHIVE_WRITE_TARGETS, DATA_EXTENSIONS, MAX_ARCHIVE_ENTRIES,
    MAX_ARCHIVE_ENTRY_BYTES, MAX_ARCHIVE_TOTAL_BYTES, SUBTITLE_EXTENSIONS,
};
use crate::media::resolve_media_tool;
use crate::system::{config_temp_path, AppState, TempCleanupStream};
use crate::vault::{escape_html, markdown_to_html, render_note_pdf};

pub const MAX_CONVERT_BYTES: usize = 250 * 1024 * 1024; // 250 MiB upload cap
const MAX_JOBS: usize = 120;
const MAX_CONCURRENT_JOBS: usize = 2;
const MAX_PENDING_JOBS: usize = 16;
const MAX_IMAGE_DIM: u32 = 8_192;
const MAX_IMAGE_ALLOC_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(120);
const FFMPEG_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const STDERR_CAP_BYTES: usize = 64 * 1024;
const STDOUT_CAP_BYTES: usize = 256 * 1024;
const EBOOK_EXTENSIONS: &[&str] = &["epub", "rtf"];
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif", "apng", "ico"];
const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "wma",
];

static CONVERT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const SUPPORTED_FORMATS_TABLE: &[(&str, &[&str])] = &[
    // Documents
    ("pdf", &["docx", "pptx", "txt"]),
    ("docx", &["pdf", "pptx", "txt", "md"]),
    ("pptx", &["pdf", "docx", "txt", "md"]),
    ("ppt", &["pdf", "docx", "txt", "md"]),
    ("txt", &["pdf", "pptx", "docx", "md"]),
    ("md", &["pdf", "pptx", "docx", "html", "txt"]),
    // Images
    ("png", &["webp", "jpg", "pdf", "bmp", "ico"]),
    ("jpg", &["webp", "png", "pdf", "bmp", "ico"]),
    ("jpeg", &["webp", "png", "pdf", "bmp", "ico"]),
    ("webp", &["png", "jpg", "pdf", "bmp", "ico"]),
    ("bmp", &["png", "webp", "jpg", "pdf", "ico"]),
    ("tiff", &["png", "webp", "jpg", "pdf"]),
    ("gif", &["png", "webp", "jpg", "pdf", "mp4", "apng"]),
    ("ico", &["png", "webp", "jpg"]),
    // Data & Spreadsheets
    ("csv", &["xlsx", "json", "jsonl", "yaml", "toml", "xml", "html"]),
    ("xlsx", &["csv", "json", "jsonl", "yaml", "toml", "xml", "html"]),
    ("json", &["jsonl", "yaml", "toml", "xml", "csv", "xlsx", "txt"]),
    ("jsonl", &["json", "yaml", "toml", "xml", "csv", "xlsx", "txt"]),
    ("ndjson", &["json", "yaml", "toml", "xml", "csv", "xlsx", "txt"]),
    ("yaml", &["json", "jsonl", "toml", "xml", "csv", "xlsx", "txt"]),
    ("yml", &["json", "jsonl", "toml", "xml", "csv", "xlsx", "txt"]),
    ("toml", &["json", "jsonl", "yaml", "xml", "csv", "xlsx", "txt"]),
    ("xml", &["json", "jsonl", "yaml", "toml", "csv", "xlsx", "txt"]),
    // Video & Media
    (
        "mp4",
        &["webm", "mov", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    ),
    (
        "mkv",
        &["mp4", "webm", "mov", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    ),
    (
        "mov",
        &["mp4", "webm", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    ),
    (
        "avi",
        &["mp4", "webm", "mov", "mkv", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    ),
    (
        "webm",
        &["mp4", "mov", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a"],
    ),
    ("apng", &["gif", "mp4", "webm", "mov", "png", "webp"]),
    // Audio cross-conversion
    ("mp3", &["wav", "aac", "flac", "ogg", "m4a", "mp4a"]),
    ("wav", &["mp3", "aac", "flac", "ogg", "m4a", "mp4a"]),
    ("aac", &["mp3", "wav", "flac", "ogg", "m4a", "mp4a"]),
    ("flac", &["mp3", "wav", "aac", "ogg", "m4a", "mp4a"]),
    ("ogg", &["mp3", "wav", "aac", "flac", "m4a", "mp4a"]),
    ("m4a", &["mp3", "wav", "aac", "flac", "ogg", "mp4a"]),
    ("mp4a", &["mp3", "wav", "aac", "flac", "ogg", "m4a"]),
    // Archives
    ("zip", &["tar.gz", "tar.bz2", "tar.xz", "tar"]),
    ("tar", &["zip", "tar.gz", "tar.bz2", "tar.xz"]),
    ("tar.gz", &["zip", "tar", "tar.bz2", "tar.xz"]),
    ("tgz", &["zip", "tar", "tar.gz", "tar.bz2", "tar.xz"]),
    ("tar.bz2", &["zip", "tar", "tar.gz", "tar.xz"]),
    ("tbz2", &["zip", "tar", "tar.gz", "tar.bz2", "tar.xz"]),
    ("tar.xz", &["zip", "tar", "tar.gz", "tar.bz2"]),
    ("txz", &["zip", "tar", "tar.gz", "tar.bz2", "tar.xz"]),
    ("7z", &["zip", "tar.gz", "tar.bz2", "tar"]),
    ("rar", &["zip", "tar.gz", "tar.bz2", "tar"]),
    // Subtitles
    ("srt", &["vtt", "ass", "ssa", "smi", "lrc", "txt"]),
    ("vtt", &["srt", "ass", "ssa", "smi", "lrc", "txt"]),
    ("ass", &["srt", "vtt", "ssa", "smi", "lrc", "txt"]),
    ("ssa", &["srt", "vtt", "ass", "smi", "lrc", "txt"]),
    ("smi", &["srt", "vtt", "ass", "ssa", "lrc", "txt"]),
    ("sami", &["srt", "vtt", "ass", "ssa", "lrc", "txt"]),
    ("lrc", &["srt", "vtt", "ass", "ssa", "smi", "txt"]),
    // E-Books & Rich Text
    ("epub", &["pdf", "txt", "md", "html"]),
    ("rtf", &["pdf", "txt", "md", "html"]),
];

const DEFAULT_TARGETS_TABLE: &[(&str, &str)] = &[
    ("pdf", "docx"),
    ("docx", "pdf"),
    ("pptx", "pdf"),
    ("ppt", "pdf"),
    ("txt", "pdf"),
    ("md", "pdf"),
    ("png", "jpg"),
    ("jpg", "png"),
    ("jpeg", "png"),
    ("webp", "png"),
    ("bmp", "png"),
    ("tiff", "png"),
    ("gif", "png"),
    ("ico", "png"),
    ("csv", "xlsx"),
    ("xlsx", "csv"),
    ("json", "yaml"),
    ("jsonl", "json"),
    ("ndjson", "json"),
    ("yaml", "json"),
    ("yml", "json"),
    ("toml", "json"),
    ("xml", "json"),
    ("apng", "gif"),
    ("mp4", "mp3"),
    ("mkv", "mp3"),
    ("mov", "mp4"),
    ("avi", "mp4"),
    ("webm", "mp4"),
    ("mp3", "wav"),
    ("wav", "mp3"),
    ("aac", "mp3"),
    ("flac", "mp3"),
    ("ogg", "mp3"),
    ("m4a", "mp3"),
    ("mp4a", "mp3"),
    ("zip", "tar.gz"),
    ("tar", "zip"),
    ("tar.gz", "zip"),
    ("tgz", "zip"),
    ("tar.bz2", "zip"),
    ("tbz2", "zip"),
    ("tar.xz", "zip"),
    ("txz", "zip"),
    ("7z", "zip"),
    ("rar", "zip"),
    ("srt", "vtt"),
    ("vtt", "srt"),
    ("ass", "srt"),
    ("ssa", "srt"),
    ("smi", "srt"),
    ("sami", "srt"),
    ("lrc", "srt"),
    ("epub", "pdf"),
    ("rtf", "pdf"),
];

struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn in_config(config_home: &Path, prefix: &str, ext: &str) -> Result<Self, String> {
        fs::create_dir_all(config_home)
            .map_err(|e| format!("Failed creating workspace temp dir: {e}"))?;
        let seq = CONVERT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let safe_ext: String = ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
            .collect();
        let suffix = if safe_ext.is_empty() { "tmp" } else { &safe_ext };
        let path = config_temp_path(config_home, prefix, seq, suffix);
        Ok(Self { path })
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn validate_clean_filename(raw: &str) -> Result<String, StatusCode> {
    let clean = safe_filename(raw)?;
    if clean.starts_with('.') {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(clean)
}

fn split_name_and_ext(clean_name: &str) -> (String, String) {
    let lower = clean_name.to_ascii_lowercase();
    for comp in [".tar.gz", ".tar.bz2", ".tar.xz"] {
        if lower.ends_with(comp) && clean_name.len() > comp.len() {
            return (
                clean_name[..clean_name.len() - comp.len()].to_string(),
                comp[1..].to_string(),
            );
        }
    }
    match clean_name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < clean_name.len() => (
            clean_name[..idx].to_string(),
            clean_name[idx + 1..].to_ascii_lowercase(),
        ),
        _ => (clean_name.to_string(), String::new()),
    }
}

fn supported_targets_for(src_ext: &str) -> Vec<&'static str> {
    let norm = src_ext.trim_start_matches('.').to_ascii_lowercase();
    let Some((_, base)) = SUPPORTED_FORMATS_TABLE.iter().find(|(k, _)| *k == norm) else {
        return Vec::new();
    };
    let mut out = base.to_vec();
    if !ARCHIVE_EXTENSIONS.contains(&norm.as_str()) {
        for arch in ["zip", "tar.gz"] {
            if !out.contains(&arch) {
                out.push(arch);
            }
        }
    }
    out
}

fn default_target_for(src_ext: &str) -> Option<&'static str> {
    let norm = src_ext.trim_start_matches('.').to_ascii_lowercase();
    DEFAULT_TARGETS_TABLE
        .iter()
        .find(|(k, _)| *k == norm)
        .map(|(_, v)| *v)
}

fn supported_formats_json() -> Value {
    let mut map = Map::new();
    for (k, _) in SUPPORTED_FORMATS_TABLE {
        let targets = supported_targets_for(k);
        map.insert(
            (*k).to_string(),
            Value::Array(targets.into_iter().map(|v| json!(v)).collect()),
        );
    }
    json!({ "formats": Value::Object(map) })
}

// =============================================================================
// Image Conversions (PNG, JPG, WEBP, BMP, ICO, TIFF, GIF, Image -> PDF)
// =============================================================================

fn flatten_to_rgb(img: &DynamicImage) -> RgbImage {
    if let DynamicImage::ImageRgb8(rgb) = img {
        return rgb.clone();
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px[3] as u32;
        let inv = 255 - a;
        let r = ((px[0] as u32 * a + 255 * inv) / 255) as u8;
        let g = ((px[1] as u32 * a + 255 * inv) / 255) as u8;
        let b = ((px[2] as u32 * a + 255 * inv) / 255) as u8;
        out.put_pixel(x, y, Rgb([r, g, b]));
    }
    out
}

fn encode_image_to_pdf(rgb: &RgbImage, jpeg_quality: u8) -> Result<Vec<u8>, String> {
    let (w, h) = rgb.dimensions();
    let mut jpeg_bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg_bytes, jpeg_quality)
        .encode_image(rgb)
        .map_err(|e| format!("Failed encoding JPEG for PDF: {e}"))?;

    // Fit image inside standard Letter page (612 x 792 pt) keeping aspect ratio.
    let (page_w, page_h) = (612.0_f64, 792.0_f64);
    let img_w = w.max(1) as f64;
    let img_h = h.max(1) as f64;
    let ratio = (page_w / img_w).min(page_h / img_h);
    let draw_w = img_w * ratio;
    let draw_h = img_h * ratio;
    let off_x = (page_w - draw_w) / 2.0;
    let off_y = (page_h - draw_h) / 2.0;

    let content_stream =
        format!("q {draw_w:.2} 0 0 {draw_h:.2} {off_x:.2} {off_y:.2} cm /Im0 Do Q\n");
    let obj4 = format!(
        "4 0 obj\n<< /Length {} >>\nstream\n{content_stream}endstream\nendobj\n",
        content_stream.len()
    );
    let obj5_head = format!(
        "5 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
        jpeg_bytes.len()
    );

    let mut objects: Vec<Vec<u8>> = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.0} {page_h:.0}] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>\nendobj\n"
        )
        .into_bytes(),
        obj4.into_bytes(),
    ];
    let mut obj5 = obj5_head.into_bytes();
    obj5.extend_from_slice(&jpeg_bytes);
    obj5.extend_from_slice(b"\nendstream\nendobj\n");
    objects.push(obj5);

    let mut pdf = Vec::with_capacity(jpeg_bytes.len() + 1024);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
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
    Ok(pdf)
}

pub(crate) fn decode_image_bounded(image_bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);

    let mut dim_reader = image::ImageReader::new(Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|e| format!("Failed reading image header: {e}"))?;
    dim_reader.limits(limits.clone());
    let (w, h) = dim_reader
        .into_dimensions()
        .map_err(|e| format!("Image exceeds safety limits or is invalid: {e}"))?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return Err(format!(
            "Image dimensions {w}x{h} exceed maximum allowed limit ({MAX_IMAGE_DIM}x{MAX_IMAGE_DIM})."
        ));
    }

    let mut decode_reader = image::ImageReader::new(Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|e| format!("Failed reading image header: {e}"))?;
    decode_reader.limits(limits);
    decode_reader
        .decode()
        .map_err(|e| format!("Failed decoding image payload: {e}"))
}

fn convert_image_file(
    image_bytes: &[u8],
    target: &str,
    quality: i32,
    scale: i32,
    out_path: &Path,
) -> Result<(), String> {
    let mut img = decode_image_bounded(image_bytes)?;
    if (1..100).contains(&scale) {
        let new_w = ((img.width() as u64 * scale as u64) / 100).max(1) as u32;
        let new_h = ((img.height() as u64 * scale as u64) / 100).max(1) as u32;
        img = img.resize_exact(new_w, new_h, FilterType::Lanczos3);
    }
    let q = quality.clamp(10, 100) as u8;

    match target {
        "jpg" | "jpeg" => {
            let rgb = flatten_to_rgb(&img);
            let file =
                File::create(out_path).map_err(|e| format!("Failed creating JPEG file: {e}"))?;
            let mut writer = BufWriter::with_capacity(65_536, file);
            JpegEncoder::new_with_quality(&mut writer, q)
                .encode_image(&rgb)
                .map_err(|e| format!("JPEG encode error: {e}"))?;
            writer.flush().map_err(|e| format!("JPEG flush error: {e}"))
        }
        "webp" => {
            let file =
                File::create(out_path).map_err(|e| format!("Failed creating WEBP file: {e}"))?;
            let mut writer = BufWriter::with_capacity(65_536, file);
            let encoder = WebPEncoder::new_lossless(&mut writer);
            match img {
                DynamicImage::ImageRgb8(ref rgb) => encoder
                    .encode(rgb.as_raw(), rgb.width(), rgb.height(), ColorType::Rgb8.into())
                    .map_err(|e| format!("WEBP encode error: {e}"))?,
                DynamicImage::ImageRgba8(ref rgba) => encoder
                    .encode(rgba.as_raw(), rgba.width(), rgba.height(), ColorType::Rgba8.into())
                    .map_err(|e| format!("WEBP encode error: {e}"))?,
                other => {
                    let rgba: RgbaImage = other.to_rgba8();
                    encoder
                        .encode(rgba.as_raw(), rgba.width(), rgba.height(), ColorType::Rgba8.into())
                        .map_err(|e| format!("WEBP encode error: {e}"))?;
                }
            }
            writer.flush().map_err(|e| format!("WEBP flush error: {e}"))
        }
        "ico" => {
            let rgba = if img.width() > 256 || img.height() > 256 {
                img.resize(256, 256, FilterType::Lanczos3).to_rgba8()
            } else {
                img.to_rgba8()
            };
            let file =
                File::create(out_path).map_err(|e| format!("Failed creating ICO file: {e}"))?;
            let mut writer = BufWriter::new(file);
            DynamicImage::ImageRgba8(rgba)
                .write_to(&mut writer, ImageFormat::Ico)
                .map_err(|e| format!("ICO encode error: {e}"))?;
            writer.flush().map_err(|e| format!("ICO flush error: {e}"))
        }
        "pdf" => {
            let rgb = flatten_to_rgb(&img);
            let pdf = encode_image_to_pdf(&rgb, q)?;
            fs::write(out_path, pdf).map_err(|e| format!("PDF write error: {e}"))
        }
        "png" => img
            .save_with_format(out_path, ImageFormat::Png)
            .map_err(|e| format!("PNG encode error: {e}")),
        "bmp" => img
            .save_with_format(out_path, ImageFormat::Bmp)
            .map_err(|e| format!("BMP encode error: {e}")),
        "tiff" => img
            .save_with_format(out_path, ImageFormat::Tiff)
            .map_err(|e| format!("TIFF encode error: {e}")),
        "gif" => img
            .save_with_format(out_path, ImageFormat::Gif)
            .map_err(|e| format!("GIF encode error: {e}")),
        _ => Err(format!("Unsupported image target format: .{target}")),
    }
}

// =============================================================================
// Document & Slide Conversions (Pure-Rust PDF / DOCX / PPTX / HTML / EPUB / RTF)
// =============================================================================

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn read_zip_entry_capped<R: Read + io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    budget: &mut u64,
) -> Result<Vec<u8>, String> {
    let entry = archive
        .by_name(name)
        .map_err(|e| format!("Missing archive entry '{name}': {e}"))?;
    let cap = (*budget).min(MAX_ARCHIVE_ENTRY_BYTES);
    let mut out = Vec::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| format!("Failed reading archive entry '{name}': {e}"))?;
    if out.len() as u64 > cap {
        return Err(format!("Document entry '{name}' exceeds size safety cap"));
    }
    *budget = budget.saturating_sub(out.len() as u64);
    Ok(out)
}

fn local_name(name: &[u8]) -> &[u8] {
    name.rsplit(|&b| b == b':').next().unwrap_or(name)
}

fn parse_pdf_literal_string(bytes: &[u8], start: usize) -> (String, usize) {
    let mut out = Vec::new();
    let mut i = start;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                i += 1;
                match bytes[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'(' => out.push(b'('),
                    b')' => out.push(b')'),
                    b'\\' => out.push(b'\\'),
                    b'0'..=b'7' => {
                        let mut val = bytes[i] - b'0';
                        for _ in 0..2 {
                            if i + 1 < bytes.len() && (b'0'..=b'7').contains(&bytes[i + 1]) {
                                i += 1;
                                val = val.wrapping_mul(8).wrapping_add(bytes[i] - b'0');
                            } else {
                                break;
                            }
                        }
                        out.push(val);
                    }
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    out.push(b')');
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    (String::from_utf8_lossy(&out).into_owned(), i)
}

fn extract_text_from_pdf_stream(stream: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while i < stream.len() {
        if stream[i] == b'(' {
            let (txt, next) = parse_pdf_literal_string(stream, i + 1);
            if !txt.is_empty() {
                if !out.is_empty() && !out.ends_with(['\n', ' ']) {
                    out.push(' ');
                }
                out.push_str(&txt);
            }
            i = next;
            continue;
        }
        if stream[i] == b'T' && i + 1 < stream.len() && matches!(stream[i + 1], b'*' | b'D' | b'd') {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    out.trim().to_string()
}

fn extract_pdf_pages_text(pdf_bytes: &[u8]) -> Vec<String> {
    let mut pages = Vec::new();
    let mut pos = 0usize;
    let needle = b"stream";
    let end_needle = b"endstream";
    let mut total_decoded = 0u64;

    while let Some(rel) = pdf_bytes[pos..]
        .windows(needle.len())
        .position(|w| w == needle)
    {
        let kw_pos = pos + rel;
        let dict_start = kw_pos.saturating_sub(256);
        let dict_slice = &pdf_bytes[dict_start..kw_pos];
        let is_flate = dict_slice
            .windows(b"FlateDecode".len())
            .any(|w| w == b"FlateDecode");

        let mut data_start = kw_pos + needle.len();
        if pdf_bytes.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if pdf_bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            pos = kw_pos + needle.len();
            continue;
        }

        let Some(end_rel) = pdf_bytes[data_start..]
            .windows(end_needle.len())
            .position(|w| w == end_needle)
        else {
            break;
        };
        let raw_stream = pdf_bytes[data_start..data_start + end_rel].trim_ascii_end();

        let decoded: Vec<u8> = if is_flate {
            let cap = MAX_ARCHIVE_TOTAL_BYTES.saturating_sub(total_decoded);
            let mut dec = Vec::new();
            if ZlibDecoder::new(raw_stream)
                .take(cap.saturating_add(1))
                .read_to_end(&mut dec)
                .is_ok()
                && dec.len() as u64 <= cap
            {
                total_decoded = total_decoded.saturating_add(dec.len() as u64);
                dec
            } else {
                Vec::new()
            }
        } else {
            raw_stream.to_vec()
        };

        if decoded.windows(2).any(|w| w == b"BT") && decoded.windows(2).any(|w| w == b"Tj" || w == b"TJ")
        {
            let text = extract_text_from_pdf_stream(&decoded);
            if !text.is_empty() {
                pages.push(text);
            }
        }
        pos = data_start + end_rel + end_needle.len();
    }
    pages
}

fn extract_docx_paragraphs(docx_bytes: &[u8]) -> Result<Vec<(u8, String)>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(docx_bytes)).map_err(|e| format!("Invalid DOCX archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("DOCX exceeds archive entry cap".to_string());
    }
    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let xml = read_zip_entry_capped(&mut archive, "word/document.xml", &mut budget)?;
    let mut rdr = XmlReader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let mut paras = Vec::new();
    let mut in_p = false;
    let mut in_t = false;
    let mut heading_level = 0u8;
    let mut cur_text = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                b"p" => {
                    in_p = true;
                    heading_level = 0;
                    cur_text.clear();
                }
                b"t" if in_p => in_t = true,
                b"pStyle" if in_p => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            let val = String::from_utf8_lossy(&attr.value).to_ascii_lowercase();
                            if val.contains("heading1") || val == "title" {
                                heading_level = 1;
                            } else if val.contains("heading2") {
                                heading_level = 2;
                            } else if val.contains("heading3") {
                                heading_level = 3;
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) if in_p && local_name(e.name().as_ref()) == b"pStyle" => {
                for attr in e.attributes().flatten() {
                    if local_name(attr.key.as_ref()) == b"val" {
                        let val = String::from_utf8_lossy(&attr.value).to_ascii_lowercase();
                        if val.contains("heading1") || val == "title" {
                            heading_level = 1;
                        } else if val.contains("heading2") {
                            heading_level = 2;
                        } else if val.contains("heading3") {
                            heading_level = 3;
                        }
                    }
                }
            }
            Ok(Event::Text(t)) if in_t => {
                if let Ok(s) = t.unescape() {
                    cur_text.push_str(&s);
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"t" => in_t = false,
                b"p" if in_p => {
                    in_p = false;
                    let trimmed = cur_text.trim().to_string();
                    if !trimmed.is_empty() {
                        paras.push((heading_level, trimmed));
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Invalid DOCX XML: {e}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(paras)
}

fn extract_pptx_slides(pptx_bytes: &[u8]) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(pptx_bytes)).map_err(|e| format!("Invalid PPTX archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("PPTX exceeds archive entry cap".to_string());
    }
    let mut slide_names: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        let name = archive
            .by_index(i)
            .map_err(|e| format!("Invalid PPTX entry: {e}"))?
            .name()
            .to_string();
        if let Some(rest) = name.strip_prefix("ppt/slides/slide").and_then(|s| s.strip_suffix(".xml"))
        {
            let num = rest.parse::<usize>().unwrap_or(i);
            slide_names.push((num, name));
        }
    }
    slide_names.sort_by_key(|(n, _)| *n);

    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let mut slides = Vec::new();
    for (idx, (_, name)) in slide_names.into_iter().enumerate() {
        let xml = read_zip_entry_capped(&mut archive, &name, &mut budget)?;
        let mut rdr = XmlReader::from_reader(xml.as_slice());
        let mut buf = Vec::new();
        let mut paras: Vec<String> = Vec::new();
        let mut in_p = false;
        let mut in_t = false;
        let mut cur = String::new();
        loop {
            match rdr.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                    b"p" => {
                        in_p = true;
                        cur.clear();
                    }
                    b"t" if in_p => in_t = true,
                    _ => {}
                },
                Ok(Event::Text(t)) if in_t => {
                    if let Ok(s) = t.unescape() {
                        cur.push_str(&s);
                    }
                }
                Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                    b"t" => in_t = false,
                    b"p" if in_p => {
                        in_p = false;
                        let trimmed = cur.trim().to_string();
                        if !trimmed.is_empty() {
                            paras.push(trimmed);
                        }
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
        let title = if paras.is_empty() {
            format!("Slide {}", idx + 1)
        } else {
            paras.remove(0)
        };
        slides.push((title, paras));
    }
    Ok(slides)
}

fn strip_html_blocks(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        let rem_l = &lower[i..];
        if rem_l.starts_with("<script") || rem_l.starts_with("<style") {
            let close_tag = if rem_l.starts_with("<script") {
                "</script>"
            } else {
                "</style>"
            };
            if let Some(end_rel) = rem_l.find(close_tag) {
                i += end_rel + close_tag.len();
                continue;
            }
            break;
        }
        if rem_l.starts_with('<') {
            if let Some(gt) = rem_l.find('>') {
                let tag = &rem_l[..=gt];
                if tag.starts_with("<br")
                    || tag.starts_with("</p")
                    || tag.starts_with("<p")
                    || tag.starts_with("<div")
                    || tag.starts_with("</div")
                    || tag.starts_with("<h")
                    || tag.starts_with("</h")
                    || tag.starts_with("<li")
                {
                    out.push('\n');
                }
                i += gt + 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn extract_epub_text(content: &[u8]) -> Result<String, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(content)).map_err(|e| format!("Invalid EPUB archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("EPUB exceeds archive entry cap".to_string());
    }
    let mut html_files = Vec::new();
    for i in 0..archive.len() {
        let name = archive
            .by_index(i)
            .map_err(|e| format!("Invalid EPUB entry: {e}"))?
            .name()
            .to_string();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm") {
            html_files.push(name);
        }
    }
    html_files.sort();
    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let mut parts = Vec::new();
    for name in html_files {
        let bytes = read_zip_entry_capped(&mut archive, &name, &mut budget)?;
        let raw = String::from_utf8_lossy(&bytes);
        let stripped = strip_html_blocks(&raw);
        let collapsed: Vec<&str> = stripped
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if !collapsed.is_empty() {
            parts.push(collapsed.join("\n"));
        }
    }
    Ok(parts.join("\n\n"))
}

fn extract_rtf_text(content: &[u8]) -> String {
    // Byte-oriented scanner so malformed \'XX escapes or backslash + UTF-8 bytes cannot panic.
    let bytes = content;
    let mut out_bytes: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut skip_depth: Option<usize> = None;

    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                let next = bytes[i];
                if next == b'*' {
                    if skip_depth.is_none() {
                        skip_depth = Some(depth);
                    }
                    i += 1;
                } else if next == b'\'' {
                    if i + 2 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit() {
                        if skip_depth.is_none() {
                            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                                if let Ok(val) = u8::from_str_radix(hex, 16) {
                                    let mut ch_buf = [0u8; 4];
                                    let s = (val as char).encode_utf8(&mut ch_buf);
                                    out_bytes.extend_from_slice(s.as_bytes());
                                }
                            }
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                } else if matches!(next, b'\\' | b'{' | b'}') {
                    if skip_depth.is_none() {
                        out_bytes.push(next);
                    }
                    i += 1;
                } else if next.is_ascii_alphabetic() {
                    let word_start = i;
                    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = std::str::from_utf8(&bytes[word_start..i]).unwrap_or("");
                    let num_start = i;
                    if i < bytes.len() && bytes[i] == b'-' {
                        i += 1;
                    }
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    let num_str = std::str::from_utf8(&bytes[num_start..i]).unwrap_or("");
                    if i < bytes.len() && bytes[i] == b' ' {
                        i += 1;
                    }
                    if skip_depth.is_none() {
                        match word {
                            "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header"
                            | "footer" => {
                                skip_depth = Some(depth);
                            }
                            "par" | "pard" | "line" => out_bytes.push(b'\n'),
                            "tab" => out_bytes.push(b'\t'),
                            "u" => {
                                if let Ok(code) = num_str.parse::<i32>() {
                                    let cp = if code < 0 { code + 65536 } else { code } as u32;
                                    if let Some(ch) = char::from_u32(cp) {
                                        let mut ch_buf = [0u8; 4];
                                        let s = ch.encode_utf8(&mut ch_buf);
                                        out_bytes.extend_from_slice(s.as_bytes());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    i += 1;
                }
            }
            b'\r' | b'\n' => i += 1,
            b => {
                if skip_depth.is_none() {
                    out_bytes.push(b);
                }
                i += 1;
            }
        }
    }
    let decoded = String::from_utf8_lossy(&out_bytes);
    decoded
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn write_docx_from_paragraphs(paras: &[(u8, String)], out_path: &Path) -> Result<(), String> {
    const CONTENT_TYPES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#;
    const ROOT_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;
    const DOC_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
    const STYLES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:rPr><w:b/><w:sz w:val="22"/></w:rPr></w:style>
</w:styles>"#;

    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>",
    );
    for (level, text) in paras {
        body.push_str("<w:p>");
        if (1..=3).contains(level) {
            body.push_str(&format!("<w:pPr><w:pStyle w:val=\"Heading{level}\"/></w:pPr>"));
        }
        body.push_str("<w:r><w:t xml:space=\"preserve\">");
        body.push_str(&xml_escape(text));
        body.push_str("</w:t></w:r></w:p>");
    }
    body.push_str("<w:sectPr/></w:body></w:document>");

    let file = File::create(out_path).map_err(|e| format!("Failed creating DOCX: {e}"))?;
    let mut zw = ZipWriter::new(BufWriter::new(file));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS),
        ("word/_rels/document.xml.rels", DOC_RELS),
        ("word/styles.xml", STYLES),
        ("word/document.xml", body.as_bytes()),
    ] {
        zw.start_file(name, opts)
            .map_err(|e| format!("DOCX write error '{name}': {e}"))?;
        zw.write_all(bytes)
            .map_err(|e| format!("DOCX payload error '{name}': {e}"))?;
    }
    zw.finish().map_err(|e| format!("DOCX finish error: {e}"))?;
    Ok(())
}

fn write_pptx_from_slides(slides: &[(String, Vec<String>)], out_path: &Path) -> Result<(), String> {
    let default_slides = vec![("FastMojo Document".to_string(), vec!["(No content)".to_string()])];
    let effective = if slides.is_empty() {
        default_slides.as_slice()
    } else {
        slides
    };

    let mut content_types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>",
    );
    for i in 1..=effective.len() {
        content_types.push_str(&format!(
            "<Override PartName=\"/ppt/slides/slide{i}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        ));
    }
    content_types.push_str("</Types>");

    const ROOT_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#;
    const SLIDE_MASTER: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>
  <p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>
</p:sldMaster>"#;
    const SLIDE_MASTER_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>"#;
    const SLIDE_LAYOUT: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="obj">
  <p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>
</p:sldLayout>"#;
    const SLIDE_LAYOUT_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>
</Relationships>"#;
    const SLIDE_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>"#;

    let mut pres_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>",
    );
    let mut sld_id_lst = String::new();
    for i in 1..=effective.len() {
        let rid = i + 1;
        pres_rels.push_str(&format!(
            "<Relationship Id=\"rId{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide{i}.xml\"/>"
        ));
        sld_id_lst.push_str(&format!("<p:sldId id=\"{}\" r:id=\"rId{rid}\"/>", 255 + i));
    }
    pres_rels.push_str("</Relationships>");

    let presentation_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\
         <p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
         <p:sldIdLst>{sld_id_lst}</p:sldIdLst>\
         <p:sldSz cx=\"9144000\" cy=\"6858000\" type=\"screen4x3\"/>\
         <p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>"
    );

    let file = File::create(out_path).map_err(|e| format!("Failed creating PPTX: {e}"))?;
    let mut zw = ZipWriter::new(BufWriter::new(file));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for (name, bytes) in [
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", ROOT_RELS),
        ("ppt/presentation.xml", presentation_xml.as_bytes()),
        ("ppt/_rels/presentation.xml.rels", pres_rels.as_bytes()),
        ("ppt/slideMasters/slideMaster1.xml", SLIDE_MASTER),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels", SLIDE_MASTER_RELS),
        ("ppt/slideLayouts/slideLayout1.xml", SLIDE_LAYOUT),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", SLIDE_LAYOUT_RELS),
    ] {
        zw.start_file(name, opts)
            .map_err(|e| format!("PPTX write error '{name}': {e}"))?;
        zw.write_all(bytes)
            .map_err(|e| format!("PPTX payload error '{name}': {e}"))?;
    }

    for (idx, (title, bullets)) in effective.iter().enumerate() {
        let num = idx + 1;
        let mut bullet_paras = String::new();
        for b in bullets {
            bullet_paras.push_str(&format!(
                "<a:p><a:r><a:rPr lang=\"en-US\" sz=\"1800\"/><a:t>{}</a:t></a:r></a:p>",
                xml_escape(b)
            ));
        }
        if bullet_paras.is_empty() {
            bullet_paras.push_str("<a:p><a:endParaRPr lang=\"en-US\"/></a:p>");
        }
        let slide_xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\
             <p:cSld><p:spTree>\
             <p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>\
             <p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr>\
             <p:spPr><a:xfrm><a:off x=\"457200\" y=\"365125\"/><a:ext cx=\"8229600\" cy=\"1143000\"/></a:xfrm></p:spPr>\
             <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\" sz=\"3200\" b=\"1\"/><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>\
             <p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content\"/><p:cNvSpPr/><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr>\
             <p:spPr><a:xfrm><a:off x=\"457200\" y=\"1600200\"/><a:ext cx=\"8229600\" cy=\"4525963\"/></a:xfrm></p:spPr>\
             <p:txBody><a:bodyPr/><a:lstStyle/>{bullet_paras}</p:txBody></p:sp>\
             </p:spTree></p:cSld></p:sld>",
            xml_escape(title)
        );
        let slide_name = format!("ppt/slides/slide{num}.xml");
        let rel_name = format!("ppt/slides/_rels/slide{num}.xml.rels");
        zw.start_file(&slide_name, opts)
            .map_err(|e| format!("PPTX slide write error: {e}"))?;
        zw.write_all(slide_xml.as_bytes())
            .map_err(|e| format!("PPTX slide payload error: {e}"))?;
        zw.start_file(&rel_name, opts)
            .map_err(|e| format!("PPTX slide rel error: {e}"))?;
        zw.write_all(SLIDE_RELS)
            .map_err(|e| format!("PPTX slide rel payload error: {e}"))?;
    }

    zw.finish().map_err(|e| format!("PPTX finish error: {e}"))?;
    Ok(())
}

fn text_to_slides(raw: &str) -> Vec<(String, Vec<String>)> {
    let blocks: Vec<&str> = if raw.contains("\n# ") {
        raw.split("\n# ").collect()
    } else {
        raw.split("\n\n\n").collect()
    };
    let mut slides = Vec::new();
    for (i, block) in blocks.into_iter().enumerate() {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let title = lines[0].trim_start_matches('#').trim();
        let title = if title.is_empty() {
            format!("Slide {}", i + 1)
        } else {
            title.to_string()
        };
        let bullets: Vec<String> = lines[1..]
            .iter()
            .map(|l| l.trim_start_matches(['-', '*', '•']).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        slides.push((
            title,
            if bullets.is_empty() {
                vec!["(Content section)".to_string()]
            } else {
                bullets
            },
        ));
    }
    slides
}

fn text_to_paragraphs(raw: &str) -> Vec<(u8, String)> {
    let mut paras = Vec::new();
    for block in raw.split("\n\n") {
        let trimmed = block.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            paras.push((3, rest.trim().to_string()));
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            paras.push((2, rest.trim().to_string()));
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            paras.push((1, rest.trim().to_string()));
        } else {
            paras.push((0, trimmed.to_string()));
        }
    }
    paras
}

fn write_html_from_md(title: &str, md_text: &str, out_path: &Path) -> Result<(), String> {
    let body = markdown_to_html(md_text);
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset='utf-8'><title>{}</title>\
         <style>body{{font-family:sans-serif;max-width:800px;margin:2rem auto;line-height:1.6;padding:0 1rem;}}</style>\
         </head><body>{body}</body></html>",
        escape_html(title)
    );
    fs::write(out_path, html).map_err(|e| format!("Failed writing HTML output: {e}"))
}

fn convert_document(
    content: &[u8],
    src_ext: &str,
    target: &str,
    stem: &str,
    out_path: &Path,
) -> Result<(), String> {
    if EBOOK_EXTENSIONS.contains(&src_ext) {
        let plain = if src_ext == "epub" {
            extract_epub_text(content)?
        } else {
            extract_rtf_text(content)
        };
        return match target {
            "pdf" => fs::write(out_path, render_note_pdf(stem, &plain))
                .map_err(|e| format!("PDF write error: {e}")),
            "html" => write_html_from_md(stem, &plain, out_path),
            _ => fs::write(out_path, plain).map_err(|e| format!("Text write error: {e}")),
        };
    }

    match (src_ext, target) {
        ("txt" | "md", "txt" | "md") => {
            fs::write(out_path, content).map_err(|e| format!("Write error: {e}"))
        }
        ("txt" | "md", "pdf") => {
            let text = String::from_utf8_lossy(content);
            fs::write(out_path, render_note_pdf(stem, &text))
                .map_err(|e| format!("PDF write error: {e}"))
        }
        ("txt" | "md", "html") => {
            let text = String::from_utf8_lossy(content);
            write_html_from_md(stem, &text, out_path)
        }
        ("txt" | "md", "docx") => {
            let text = String::from_utf8_lossy(content);
            write_docx_from_paragraphs(&text_to_paragraphs(&text), out_path)
        }
        ("txt" | "md", "pptx") => {
            let text = String::from_utf8_lossy(content);
            write_pptx_from_slides(&text_to_slides(&text), out_path)
        }
        ("pdf", "txt") => {
            let pages = extract_pdf_pages_text(content);
            let mut out = String::new();
            for (i, text) in pages.iter().enumerate() {
                out.push_str(&format!("--- Page {} ---\n{}\n\n", i + 1, text));
            }
            fs::write(out_path, out).map_err(|e| format!("Text write error: {e}"))
        }
        ("pdf", "docx") => {
            let pages = extract_pdf_pages_text(content);
            let paras: Vec<(u8, String)> = pages
                .into_iter()
                .enumerate()
                .map(|(i, t)| (0, format!("Page {}\n{t}", i + 1)))
                .collect();
            write_docx_from_paragraphs(&paras, out_path)
        }
        ("pdf", "pptx") => {
            let pages = extract_pdf_pages_text(content);
            let slides: Vec<(String, Vec<String>)> = pages
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    let lines: Vec<String> = t
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect();
                    if lines.is_empty() {
                        (format!("Page {}", i + 1), vec!["(Slide content)".to_string()])
                    } else {
                        let title = lines[0].clone();
                        let bullets = if lines.len() > 1 {
                            lines[1..].iter().take(8).cloned().collect()
                        } else {
                            vec!["(Slide content)".to_string()]
                        };
                        (title, bullets)
                    }
                })
                .collect();
            write_pptx_from_slides(&slides, out_path)
        }
        ("docx", "txt") => {
            let paras = extract_docx_paragraphs(content)?;
            let out = paras
                .into_iter()
                .map(|(_, t)| t)
                .collect::<Vec<_>>()
                .join("\n\n");
            fs::write(out_path, out).map_err(|e| format!("Text write error: {e}"))
        }
        ("docx", "md") => {
            let paras = extract_docx_paragraphs(content)?;
            let out = paras
                .into_iter()
                .map(|(lvl, t)| match lvl {
                    1 => format!("# {t}"),
                    2 => format!("## {t}"),
                    3 => format!("### {t}"),
                    _ => t,
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            fs::write(out_path, out).map_err(|e| format!("Markdown write error: {e}"))
        }
        ("docx", "pdf") => {
            let paras = extract_docx_paragraphs(content)?;
            let md = paras
                .into_iter()
                .map(|(lvl, t)| match lvl {
                    1 => format!("# {t}"),
                    2 => format!("## {t}"),
                    3 => format!("### {t}"),
                    _ => t,
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            fs::write(out_path, render_note_pdf(stem, &md))
                .map_err(|e| format!("PDF write error: {e}"))
        }
        ("docx", "pptx") => {
            let paras = extract_docx_paragraphs(content)?;
            let mut slides = Vec::new();
            let mut cur_title = "Document Overview".to_string();
            let mut cur_bullets = Vec::new();
            for (lvl, text) in paras {
                if lvl > 0 {
                    if !cur_bullets.is_empty() || cur_title != "Document Overview" {
                        slides.push((cur_title, std::mem::take(&mut cur_bullets)));
                    }
                    cur_title = text;
                } else {
                    cur_bullets.push(text);
                }
            }
            if !cur_bullets.is_empty() || cur_title != "Document Overview" {
                slides.push((cur_title, cur_bullets));
            }
            write_pptx_from_slides(&slides, out_path)
        }
        ("pptx" | "ppt", "txt") => {
            let slides = extract_pptx_slides(content)?;
            let mut out = String::new();
            for (i, (title, bullets)) in slides.iter().enumerate() {
                out.push_str(&format!("=== Slide {}: {} ===\n", i + 1, title));
                for b in bullets {
                    out.push_str(&format!("• {b}\n"));
                }
                out.push('\n');
            }
            fs::write(out_path, out).map_err(|e| format!("Text write error: {e}"))
        }
        ("pptx" | "ppt", "md") => {
            let slides = extract_pptx_slides(content)?;
            let mut out = String::from("# Presentation Slides\n\n");
            for (i, (title, bullets)) in slides.iter().enumerate() {
                out.push_str(&format!("## Slide {}: {}\n\n", i + 1, title));
                for b in bullets {
                    out.push_str(&format!("- {b}\n"));
                }
                out.push('\n');
            }
            fs::write(out_path, out).map_err(|e| format!("Markdown write error: {e}"))
        }
        ("pptx" | "ppt", "docx") => {
            let slides = extract_pptx_slides(content)?;
            let mut paras = vec![(1, "Presentation Outline".to_string())];
            for (i, (title, bullets)) in slides.into_iter().enumerate() {
                paras.push((2, format!("{}. {}", i + 1, title)));
                for b in bullets {
                    paras.push((0, format!("• {b}")));
                }
            }
            write_docx_from_paragraphs(&paras, out_path)
        }
        ("pptx" | "ppt", "pdf") => {
            let slides = extract_pptx_slides(content)?;
            let mut md = String::new();
            for (i, (title, bullets)) in slides.iter().enumerate() {
                md.push_str(&format!("# Slide {}: {}\n", i + 1, title));
                for b in bullets {
                    md.push_str(&format!("- {b}\n"));
                }
                md.push('\n');
            }
            fs::write(out_path, render_note_pdf(stem, &md))
                .map_err(|e| format!("PDF write error: {e}"))
        }
        (_, "pptx") => write_pptx_from_slides(
            &[(
                "Imported Document".to_string(),
                vec!["Direct conversion via FastMojo File Studio.".to_string()],
            )],
            out_path,
        ),
        _ => Err(format!("Unhandled conversion pair: .{src_ext} -> .{target}")),
    }
}

// =============================================================================
// Media Conversions (FFmpeg via native_lib_dir/libffmpeg.so or PATH)
// =============================================================================

fn sanitize_bitrate(raw: Option<&str>) -> String {
    let candidate = raw.unwrap_or("192k").trim();
    if candidate.is_empty() || candidate.len() > 8 {
        return "192k".to_string();
    }
    let lower = candidate.to_ascii_lowercase();
    let (digits, ok_suffix) = if let Some(d) = lower.strip_suffix(['k', 'm']) {
        (d, true)
    } else {
        (lower.as_str(), true)
    };
    if ok_suffix && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        lower
    } else {
        "192k".to_string()
    }
}

fn drain_pipe_bounded<R: Read + Send + 'static>(
    mut reader: R,
    cap: usize,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut chunk = [0u8; 4_096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.len() < cap {
                        let keep = n.min(cap - out.len());
                        out.extend_from_slice(&chunk[..keep]);
                    }
                }
            }
        }
        out
    })
}

fn run_command_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    capture_stdout: bool,
) -> Result<(bool, String, String), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(if capture_stdout {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed launching FFmpeg: {e}"))?;

    // Drain pipes concurrently on helper threads so >64 KiB output can never deadlock wait.
    let stdout_handle = child
        .stdout
        .take()
        .map(|s| drain_pipe_bounded(s, STDOUT_CAP_BYTES));
    let stderr_handle = child
        .stderr
        .take()
        .map(|s| drain_pipe_bounded(s, STDERR_CAP_BYTES));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err("FFmpeg command timed out.".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => break Err(format!("Failed monitoring FFmpeg process: {e}")),
        }
    };

    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let st = status?;
    Ok((
        st.success(),
        String::from_utf8_lossy(&stdout_bytes).into_owned(),
        String::from_utf8_lossy(&stderr_bytes).into_owned(),
    ))
}

fn available_encoders(ffmpeg_bin: &Path) -> String {
    let mut cmd = Command::new(ffmpeg_bin);
    crate::media::hide_console_window(&mut cmd);
    cmd.args(["-hide_banner", "-encoders"]);
    run_command_with_timeout(cmd, FFMPEG_PROBE_TIMEOUT, true)
        .map(|(ok, out, _)| if ok { out } else { String::new() })
        .unwrap_or_default()
}

/// Parses exact column-2 encoder token from `ffmpeg -encoders` output (never substring match).
fn pick_encoder<'a>(list: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let mut found: Vec<&str> = Vec::new();
    for line in list.lines() {
        let mut parts = line.split_whitespace();
        let (Some(flags), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if flags.len() >= 6
            && matches!(flags.as_bytes()[0], b'A' | b'V' | b'S')
            && flags
                .bytes()
                .all(|b| matches!(b, b'A' | b'V' | b'S' | b'F' | b'X' | b'B' | b'D' | b'.'))
        {
            found.push(name);
        }
    }
    candidates
        .iter()
        .copied()
        .find(|cand| found.contains(cand))
}

fn convert_media(
    content: &[u8],
    src_ext: &str,
    target: &str,
    bitrate: Option<&str>,
    out_path: &Path,
    config_home: &Path,
) -> Result<(), String> {
    let Some(ffmpeg_bin) = resolve_media_tool(None, "ffmpeg") else {
        return Err("FFmpeg is not installed or available in this environment.".to_string());
    };
    let tmp_in = TempFileGuard::in_config(config_home, "fastmojo_ffmpeg_in", src_ext)?;
    fs::write(&tmp_in.path, content).map_err(|e| format!("Failed staging media input: {e}"))?;

    let br = sanitize_bitrate(bitrate);
    let encoders = available_encoders(&ffmpeg_bin);
    let mut cmd = Command::new(&ffmpeg_bin);
    crate::media::hide_console_window(&mut cmd);
    cmd.args([
        "-nostdin",
        "-loglevel",
        "error",
        "-nostats",
        "-protocol_whitelist",
        "file,pipe",
        "-y",
        "-i",
    ])
    .arg(&tmp_in.path);

    match target {
        "gif" => {
            cmd.args(["-t", "15", "-vf", "fps=10,scale=480:-1:flags=lanczos"]);
        }
        "apng" => {
            cmd.args([
                "-t",
                "15",
                "-vf",
                "fps=10,scale=480:-1:flags=lanczos",
                "-f",
                "apng",
                "-plays",
                "0",
            ]);
        }
        "mp3" => {
            let Some(enc) = pick_encoder(&encoders, &["libmp3lame", "mp3_mf"]) else {
                return Err("No MP3 encoder (libmp3lame/mp3_mf) is available in this FFmpeg build.".to_string());
            };
            cmd.args(["-vn", "-b:a", &br, "-c:a", enc]);
        }
        "mp4a" => {
            cmd.args(["-vn", "-b:a", &br, "-c:a", "aac", "-f", "mp4"]);
        }
        "aac" | "m4a" => {
            cmd.args(["-vn", "-b:a", &br, "-c:a", "aac"]);
        }
        "ogg" => {
            let Some(enc) = pick_encoder(&encoders, &["libvorbis", "libopus"]) else {
                return Err("No OGG encoder (libvorbis/libopus) is available in this FFmpeg build.".to_string());
            };
            cmd.args(["-vn", "-b:a", &br, "-c:a", enc]);
        }
        "wav" | "flac" => {
            cmd.arg("-vn");
        }
        "mp4" | "mov" | "mkv" | "avi" => {
            let v_enc = pick_encoder(
                &encoders,
                &["libx264", "libopenh264", "h264_mediacodec", "mpeg4"],
            )
            .unwrap_or("mpeg4");
            cmd.args(["-c:v", v_enc, "-c:a", "aac"]);
        }
        "webm" => {
            let Some(v_enc) = pick_encoder(&encoders, &["libvpx-vp9", "libvpx"]) else {
                return Err("No WebM video encoder (libvpx-vp9/libvpx) is available in this FFmpeg build.".to_string());
            };
            let Some(a_enc) = pick_encoder(&encoders, &["libopus", "libvorbis"]) else {
                return Err("No WebM audio encoder (libopus/libvorbis) is available in this FFmpeg build.".to_string());
            };
            cmd.args(["-c:v", v_enc, "-c:a", a_enc]);
        }
        _ => {}
    }
    cmd.arg(out_path);

    let (ok, _stdout, stderr) = run_command_with_timeout(cmd, FFMPEG_TIMEOUT, false)?;
    let out_size = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    if !ok || out_size == 0 {
        let tail: String = stderr.chars().rev().take(360).collect::<String>().chars().rev().collect();
        return Err(format!("FFmpeg conversion failed: {tail}"));
    }
    Ok(())
}

// =============================================================================
// Core Conversion Dispatcher
// =============================================================================

#[derive(Debug, Clone)]
pub struct ConvertRequestParams {
    pub filename: String,
    pub content: Vec<u8>,
    pub target_format: Option<String>,
    pub quality: Option<i32>,
    pub scale: Option<i32>,
    pub bitrate: Option<String>,
}

pub(crate) fn convert_document_sync(
    params: ConvertRequestParams,
    converted_dir: &Path,
    config_home: &Path,
    cancel_flag: Option<&AtomicBool>,
) -> Value {
    if cancel_flag.map(|f| f.load(Ordering::SeqCst)).unwrap_or(false) {
        return json!({ "success": false, "error": "Cancelled by user" });
    }
    let clean_name = match validate_clean_filename(&params.filename) {
        Ok(n) => n,
        Err(_) => return json!({ "success": false, "error": "Invalid upload filename." }),
    };
    let (stem, src_ext) = split_name_and_ext(&clean_name);
    if src_ext.is_empty() {
        return json!({ "success": false, "error": "Uploaded file has no extension." });
    }

    let valid_targets = supported_targets_for(&src_ext);
    if valid_targets.is_empty() {
        let supported: Vec<&str> = SUPPORTED_FORMATS_TABLE.iter().map(|(k, _)| *k).collect();
        return json!({
            "success": false,
            "error": format!("Unsupported input format '.{src_ext}'. Supported: {}", supported.join(", "))
        });
    }

    let target = params
        .target_format
        .as_deref()
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .or_else(|| default_target_for(&src_ext).map(str::to_string))
        .unwrap_or_default();

    if !valid_targets.contains(&target.as_str()) {
        return json!({
            "success": false,
            "error": format!(
                "Cannot convert '.{src_ext}' to '.{target}'. Available targets: {}",
                valid_targets.join(", ")
            )
        });
    }

    if let Err(e) = fs::create_dir_all(converted_dir) {
        return json!({ "success": false, "error": format!("Storage error: {e}") });
    }
    let out_filename = format!("{stem}.{target}");
    let dest_path = match safe_resolve(converted_dir, &out_filename) {
        Ok(p) => p,
        Err(_) => return json!({ "success": false, "error": "Invalid output filename." }),
    };
    let tmp_out = match TempFileGuard::in_config(config_home, "fastmojo_conv_out", &target) {
        Ok(g) => g,
        Err(e) => return json!({ "success": false, "error": e }),
    };

    let result = if ARCHIVE_EXTENSIONS.contains(&src_ext.as_str())
        || ARCHIVE_WRITE_TARGETS.contains(&target.as_str())
    {
        convert_archive(
            &params.content,
            &src_ext,
            &target,
            &tmp_out.path,
            &clean_name,
            config_home,
        )
    } else if MEDIA_EXTENSIONS.contains(&src_ext.as_str())
        || (matches!(src_ext.as_str(), "gif" | "apng")
            && matches!(target.as_str(), "mp4" | "webm" | "mov" | "mkv" | "avi" | "gif" | "apng"))
    {
        convert_media(
            &params.content,
            &src_ext,
            &target,
            params.bitrate.as_deref(),
            &tmp_out.path,
            config_home,
        )
    } else if DATA_EXTENSIONS.contains(&src_ext.as_str()) {
        convert_structured_data(&params.content, &src_ext, &target, &tmp_out.path)
    } else if SUBTITLE_EXTENSIONS.contains(&src_ext.as_str()) {
        convert_subtitles(&params.content, &src_ext, &target, &tmp_out.path)
    } else if IMAGE_EXTENSIONS.contains(&src_ext.as_str())
        && (matches!(target.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "gif" | "ico" | "pdf"))
    {
        convert_image_file(
            &params.content,
            &target,
            params.quality.unwrap_or(85),
            params.scale.unwrap_or(100),
            &tmp_out.path,
        )
    } else {
        convert_document(&params.content, &src_ext, &target, &stem, &tmp_out.path)
    };

    if let Err(err) = result {
        return json!({ "success": false, "error": err });
    }
    if cancel_flag.map(|f| f.load(Ordering::SeqCst)).unwrap_or(false) {
        return json!({ "success": false, "error": "Cancelled by user" });
    }

    // Rename across same mount first, falling back to copy if dirs live on different volumes.
    if fs::rename(&tmp_out.path, &dest_path).is_err() {
        if let Err(e) = fs::copy(&tmp_out.path, &dest_path) {
            return json!({ "success": false, "error": format!("Failed saving converted output: {e}") });
        }
    }
    let size = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
    let direction = format!("{} → {}", src_ext.to_ascii_uppercase(), target.to_ascii_uppercase());
    json!({
        "success": true,
        "filename": out_filename,
        "direction": direction,
        "size": size,
    })
}

// =============================================================================
// Bounded Async Conversion Job Queue (matching backend/services/jobs.py)
// =============================================================================

#[derive(Clone)]
struct JobRecord {
    job_id: String,
    source_name: String,
    status: String,
    progress: u8,
    stage: String,
    filename: Option<String>,
    direction: Option<String>,
    error: Option<String>,
    cancelled: Arc<AtomicBool>,
}

impl JobRecord {
    fn to_json(&self) -> Value {
        json!({
            "success": true,
            "job_id": self.job_id,
            "source_name": self.source_name,
            "status": self.status,
            "progress": self.progress,
            "stage": self.stage,
            "filename": self.filename,
            "direction": self.direction,
            "error": self.error,
        })
    }

    fn is_terminal(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "failed" | "cancelled")
    }
}

#[derive(Default)]
struct JobStore {
    order: Vec<String>,
    jobs: HashMap<String, JobRecord>,
}

impl JobStore {
    fn active_count(&self) -> usize {
        self.jobs.values().filter(|j| !j.is_terminal()).count()
    }

    fn prune_old(&mut self) {
        if self.jobs.len() < MAX_JOBS {
            return;
        }
        let target_remove = (self.jobs.len() + 1).saturating_sub(MAX_JOBS);
        let mut removed = 0usize;
        let mut i = 0usize;
        while i < self.order.len() && removed < target_remove {
            let is_term = self
                .jobs
                .get(&self.order[i])
                .map(JobRecord::is_terminal)
                .unwrap_or(true);
            if is_term {
                let id = self.order.remove(i);
                self.jobs.remove(&id);
                removed += 1;
            } else {
                i += 1;
            }
        }
    }
}

struct JobPanicGuard {
    queue: ConvertJobQueue,
    job_id: String,
    cancel_flag: Arc<AtomicBool>,
    finished: bool,
}

impl Drop for JobPanicGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.queue.fail_job_if_active(
                &self.job_id,
                &self.cancel_flag,
                "Conversion task panicked",
            );
        }
    }
}

/// Thread-safe async conversion job registry scoped per `AppState` (max 2 concurrent workers).
#[derive(Clone)]
pub struct ConvertJobQueue {
    inner: Arc<Mutex<JobStore>>,
    permits: Arc<tokio::sync::Semaphore>,
}

impl Default for ConvertJobQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl ConvertJobQueue {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(JobStore::default())),
            permits: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_JOBS)),
        }
    }

    fn generate_job_id() -> String {
        let mut raw = [0u8; 6];
        let _ = getrandom::getrandom(&mut raw);
        let mut out = String::with_capacity(12);
        for b in raw {
            out.push_str(&format!("{b:02x}"));
        }
        out
    }

    fn mark_running(&self, jid: &str, cancel_flag: &AtomicBool) -> bool {
        let Ok(mut store) = self.inner.lock() else {
            return false;
        };
        let Some(job) = store.jobs.get_mut(jid) else {
            return false;
        };
        if job.status == "cancelled" || cancel_flag.load(Ordering::SeqCst) {
            return false;
        }
        job.status = "running".to_string();
        job.progress = 35;
        job.stage = format!("Converting {}…", job.source_name);
        true
    }

    fn finish_job(&self, jid: &str, cancel_flag: &AtomicBool, res: Value) {
        let Ok(mut store) = self.inner.lock() else {
            return;
        };
        let Some(job) = store.jobs.get_mut(jid) else {
            return;
        };
        if job.status == "cancelled" || cancel_flag.load(Ordering::SeqCst) {
            return;
        }
        if res.get("success").and_then(Value::as_bool) == Some(true) {
            job.status = "completed".to_string();
            job.progress = 100;
            job.stage = "Completed".to_string();
            job.filename = res.get("filename").and_then(Value::as_str).map(str::to_string);
            job.direction = res.get("direction").and_then(Value::as_str).map(str::to_string);
        } else {
            job.status = "failed".to_string();
            job.progress = 100;
            job.stage = "Failed".to_string();
            job.error = res
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| Some("Conversion failed".to_string()));
        }
    }

    fn fail_job_if_active(&self, jid: &str, cancel_flag: &AtomicBool, msg: &str) {
        let Ok(mut store) = self.inner.lock() else {
            return;
        };
        let Some(job) = store.jobs.get_mut(jid) else {
            return;
        };
        if !job.is_terminal() && !cancel_flag.load(Ordering::SeqCst) {
            job.status = "failed".to_string();
            job.progress = 100;
            job.stage = "Failed".to_string();
            job.error = Some(msg.to_string());
        }
    }

    pub fn submit(
        &self,
        mut params: ConvertRequestParams,
        converted_dir: PathBuf,
        config_home: PathBuf,
    ) -> Result<String, String> {
        let job_id = Self::generate_job_id();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let rec = JobRecord {
            job_id: job_id.clone(),
            source_name: params.filename.clone(),
            status: "queued".to_string(),
            progress: 10,
            stage: "Queued".to_string(),
            filename: None,
            direction: None,
            error: None,
            cancelled: Arc::clone(&cancel_flag),
        };
        {
            let mut store = self
                .inner
                .lock()
                .map_err(|_| "Job store unavailable".to_string())?;
            if store.active_count() >= MAX_CONCURRENT_JOBS + MAX_PENDING_JOBS {
                return Err(
                    "Conversion job queue is full. Please wait for active jobs to finish."
                        .to_string(),
                );
            }
            store.prune_old();
            store.order.push(job_id.clone());
            store.jobs.insert(job_id.clone(), rec);
        }

        // Spill payload to config_home so queued jobs never retain up to 250 MiB in RAM.
        let staged_in = match TempFileGuard::in_config(&config_home, "fastmojo_job_in", "bin") {
            Ok(g) => g,
            Err(err) => {
                self.fail_job_if_active(&job_id, &cancel_flag, &err);
                return Err(err);
            }
        };
        let payload = std::mem::take(&mut params.content);
        if let Err(err) = fs::write(&staged_in.path, &payload) {
            let msg = format!("Failed staging conversion job payload: {err}");
            self.fail_job_if_active(&job_id, &cancel_flag, &msg);
            return Err(msg);
        }
        drop(payload);

        let queue = self.clone();
        let jid = job_id.clone();
        tokio::spawn(async move {
            let mut guard = JobPanicGuard {
                queue: queue.clone(),
                job_id: jid.clone(),
                cancel_flag: Arc::clone(&cancel_flag),
                finished: false,
            };
            let _staged_in = staged_in;
            let Ok(_permit) = Arc::clone(&queue.permits).acquire_owned().await else {
                queue.fail_job_if_active(&jid, &cancel_flag, "Job scheduler shut down");
                guard.finished = true;
                return;
            };
            if !queue.mark_running(&jid, &cancel_flag) {
                guard.finished = true;
                return;
            }
            let cancel_for_work = Arc::clone(&cancel_flag);
            let res = tokio::task::spawn_blocking(move || {
                let staged = _staged_in;
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    match fs::read(&staged.path) {
                        Ok(bytes) => {
                            params.content = bytes;
                            drop(staged);
                            convert_document_sync(
                                params,
                                &converted_dir,
                                &config_home,
                                Some(&cancel_for_work),
                            )
                        }
                        Err(e) => {
                            json!({ "success": false, "error": format!("Failed reading staged job payload: {e}") })
                        }
                    }
                }))
            })
            .await;

            match res {
                Ok(Ok(val)) => queue.finish_job(&jid, &cancel_flag, val),
                _ => queue.fail_job_if_active(&jid, &cancel_flag, "Conversion task panicked"),
            }
            guard.finished = true;
        });
        Ok(job_id)
    }

    pub fn status(&self, job_id: &str) -> Value {
        let Ok(store) = self.inner.lock() else {
            return json!({ "success": false, "error": "Job store unavailable" });
        };
        match store.jobs.get(job_id) {
            Some(job) => job.to_json(),
            None => json!({ "success": false, "error": "Job not found" }),
        }
    }

    pub fn cancel(&self, job_id: &str) -> Value {
        let Ok(mut store) = self.inner.lock() else {
            return json!({ "success": false, "error": "Job store unavailable" });
        };
        let Some(job) = store.jobs.get_mut(job_id) else {
            return json!({ "success": false, "error": "Job not found" });
        };
        if matches!(job.status.as_str(), "queued" | "running") {
            job.cancelled.store(true, Ordering::SeqCst);
            job.status = "cancelled".to_string();
            job.progress = 100;
            job.stage = "Cancelled".to_string();
            job.error = Some("Cancelled by user".to_string());
        }
        job.to_json()
    }
}

// =============================================================================
// Streaming Multipart Reader (with explicit byte cap — never buffers unbounded)
// =============================================================================

pub(crate) async fn parse_convert_multipart_bounded(
    mut multipart: Multipart,
    max_bytes: usize,
) -> Result<ConvertRequestParams, (StatusCode, Value)> {
    let mut filename = String::new();
    let mut content = Vec::new();
    let mut target_format = None;
    let mut quality = None;
    let mut scale = None;
    let mut bitrate = None;
    let mut total_bytes = 0usize;
    let mut saw_file = false;

    loop {
        let next = multipart
            .next_field()
            .await
            .map_err(|_| (StatusCode::BAD_REQUEST, json!({ "success": false, "error": "Malformed multipart payload." })))?;
        let Some(mut field) = next else {
            break;
        };
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            if saw_file {
                return Err((
                    StatusCode::BAD_REQUEST,
                    json!({ "success": false, "error": "Duplicate file field in multipart upload." }),
                ));
            }
            saw_file = true;
            if let Some(fname) = field.file_name() {
                filename = fname.trim().to_string();
            }
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|_| (StatusCode::BAD_REQUEST, json!({ "success": false, "error": "Failed reading uploaded file." })))?
            {
                total_bytes = total_bytes.saturating_add(chunk.len());
                if total_bytes > max_bytes {
                    return Err((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        json!({ "success": false, "error": "Uploaded file exceeds maximum allowed size." }),
                    ));
                }
                content.extend_from_slice(&chunk);
            }
        } else {
            let mut val_bytes = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|_| (StatusCode::BAD_REQUEST, json!({ "success": false, "error": "Failed reading form field." })))?
            {
                total_bytes = total_bytes.saturating_add(chunk.len());
                if total_bytes > max_bytes {
                    return Err((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        json!({ "success": false, "error": "Upload payload exceeds maximum allowed size." }),
                    ));
                }
                val_bytes.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&val_bytes).trim().to_string();
            match name.as_str() {
                "target_format" if !text.is_empty() => target_format = Some(text),
                "quality" => quality = text.parse::<i32>().ok(),
                "scale" => scale = text.parse::<i32>().ok(),
                "bitrate" if !text.is_empty() => bitrate = Some(text),
                _ => {}
            }
        }
    }

    if filename.is_empty() {
        return Err((
            StatusCode::OK,
            json!({ "success": false, "error": "No file uploaded." }),
        ));
    }

    Ok(ConvertRequestParams {
        filename,
        content,
        target_format,
        quality,
        scale,
        bitrate,
    })
}

fn sanitize_content_disposition_name(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n' | '\0'))
        .collect()
}

// =============================================================================
// HTTP Handlers (all 9 /api/convert* endpoints)
// =============================================================================

/// `POST /api/convert` — synchronous multipart conversion persisted into `converted/`.
pub async fn convert_file(State(state): State<AppState>, multipart: Multipart) -> Response {
    let params = match parse_convert_multipart_bounded(multipart, MAX_CONVERT_BYTES).await {
        Ok(p) => p,
        Err((status, body)) => return (status, Json(body)).into_response(),
    };
    let (converted_dir, config_home) = match state.inner.dirs.read() {
        Ok(d) => (d.converted.clone(), d.config_home.clone()),
        Err(_) => return Json(json!({ "success": false, "error": "Workspace lock poisoned" })).into_response(),
    };
    // Share the MAX_CONCURRENT_JOBS semaphore with async jobs so sync uploads cannot bypass it.
    let Ok(permit) = Arc::clone(&state.inner.convert_jobs.permits)
        .acquire_owned()
        .await
    else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "success": false, "error": "Conversion scheduler unavailable" })),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || {
        // Hold the permit inside the blocking task so client disconnects never bypass concurrency limits.
        let _permit = permit;
        convert_document_sync(params, &converted_dir, &config_home, None)
    })
    .await
    {
        Ok(val) => Json(val).into_response(),
        Err(_) => Json(json!({ "success": false, "error": "Conversion task panicked" })).into_response(),
    }
}

/// `GET /api/convert/formats` — returns the desktop-parity format matrix.
pub async fn convert_formats() -> Json<Value> {
    Json(supported_formats_json())
}

/// `GET /api/convert/list` — lists non-hidden files inside `converted/` newest first.
pub async fn convert_list(State(state): State<AppState>) -> Response {
    let converted_dir = match state.inner.dirs.read() {
        Ok(d) => d.converted.clone(),
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "files": [] }))).into_response(),
    };
    let files = tokio::task::spawn_blocking(move || {
        let Ok(rd) = fs::read_dir(&converted_dir) else {
            return Vec::new();
        };
        let mut items: Vec<(f64, String, u64)> = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    let modified = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);
                    items.push((modified, name, meta.len()));
                }
            }
        }
        items.sort_by(|a, b| b.0.total_cmp(&a.0));
        items
            .into_iter()
            .map(|(modified, filename, size)| {
                json!({
                    "filename": filename,
                    "size": size,
                    "modified": modified,
                })
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();

    Json(json!({ "files": files })).into_response()
}

/// `GET /api/convert/batch-zip` — streams all converted files as a ZIP built in `config_home`.
pub async fn download_batch_zip(State(state): State<AppState>) -> Response {
    let (converted_dir, config_home) = match state.inner.dirs.read() {
        Ok(d) => (d.converted.clone(), d.config_home.clone()),
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "detail": "Workspace lock poisoned" })),
            )
                .into_response()
        }
    };
    let (tmp_zip, size) = match tokio::task::spawn_blocking(move || {
        create_batch_zip(&converted_dir, &config_home)
    })
    .await
    {
        Ok(Ok(pair)) => pair,
        _ => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "detail": "Failed creating batch ZIP" })),
            )
                .into_response()
        }
    };

    let Ok(file) = tokio::fs::File::open(&tmp_zip).await else {
        let _ = fs::remove_file(&tmp_zip);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Failed opening batch ZIP" })),
        )
            .into_response();
    };
    let stream = TempCleanupStream {
        inner: ReaderStream::with_capacity(file, 65_536),
        cleanup_path: Some(tmp_zip),
    };
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"FastMojo_Batch_Converted.zip\"".to_string(),
            ),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

#[derive(Debug, Default, Deserialize)]
pub struct DownloadQuery {
    #[serde(default)]
    pub inline: Option<u8>,
}

/// `GET /api/convert/download/{filename}` — downloads (or previews inline when `?inline=1`) a converted file.
pub async fn download_converted(
    State(state): State<AppState>,
    AxumPath(filename): AxumPath<String>,
    Query(query): Query<DownloadQuery>,
) -> Response {
    let clean_name = match validate_clean_filename(&filename) {
        Ok(n) => n,
        Err(status) => {
            return (status, Json(json!({ "detail": "Invalid filename" }))).into_response()
        }
    };
    let (converted_dir, uploads_dir) = match state.inner.dirs.read() {
        Ok(d) => (d.converted.clone(), d.uploads.clone()),
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "detail": "Workspace lock poisoned" })),
            )
                .into_response()
        }
    };

    let target_path = match safe_resolve(&converted_dir, &clean_name) {
        Ok(p) if p.is_file() => p,
        Ok(_) => match safe_resolve(&uploads_dir, &clean_name) {
            Ok(lp) if lp.is_file() => lp,
            Ok(_) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "detail": "Converted file not found" })),
                )
                    .into_response()
            }
            Err(status) => {
                return (status, Json(json!({ "detail": "Invalid filename" }))).into_response()
            }
        },
        Err(status) => {
            return (status, Json(json!({ "detail": "Invalid filename" }))).into_response()
        }
    };

    let Ok(file) = tokio::fs::File::open(&target_path).await else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Converted file not found" })),
        )
            .into_response();
    };
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let safe_disp = sanitize_content_disposition_name(&clean_name);
    let is_inline = query.inline.unwrap_or(0) != 0;
    let content_type = if is_inline {
        match clean_name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "pdf" => "application/pdf",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            "mp4" => "video/mp4",
            "webm" => "video/webm",
            "mp3" => "audio/mpeg",
            "wav" => "audio/wav",
            "ogg" => "audio/ogg",
            "opus" => "audio/opus",
            "txt" => "text/plain; charset=utf-8",
            "html" => "text/html; charset=utf-8",
            _ => "application/octet-stream",
        }
    } else {
        "application/octet-stream"
    };
    let disp_kind = if is_inline { "inline" } else { "attachment" };
    let stream = ReaderStream::with_capacity(file, 65_536);
    (
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("{disp_kind}; filename=\"{safe_disp}\""),
            ),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

/// `DELETE /api/convert/delete/{filename}` — removes a converted file inside `converted/`.
pub async fn delete_converted(
    State(state): State<AppState>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    let clean_name = match validate_clean_filename(&filename) {
        Ok(n) => n,
        Err(status) => {
            return (status, Json(json!({ "detail": "Invalid filename" }))).into_response()
        }
    };
    let converted_dir = match state.inner.dirs.read() {
        Ok(d) => d.converted.clone(),
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "detail": "Workspace lock poisoned" })),
            )
                .into_response()
        }
    };
    let target_path = match safe_resolve(&converted_dir, &clean_name) {
        Ok(p) => p,
        Err(status) => {
            return (status, Json(json!({ "detail": "Invalid filename" }))).into_response()
        }
    };
    if !tokio::fs::metadata(&target_path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "Converted file not found" })),
        )
            .into_response();
    }
    if tokio::fs::remove_file(&target_path).await.is_err() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Failed deleting converted file" })),
        )
            .into_response();
    }
    Json(json!({ "success": true, "filename": clean_name })).into_response()
}

/// `POST /api/convert/jobs` — submits a background conversion job returning `job_id`.
pub async fn create_convert_job(State(state): State<AppState>, multipart: Multipart) -> Response {
    let params = match parse_convert_multipart_bounded(multipart, MAX_CONVERT_BYTES).await {
        Ok(p) => p,
        Err((status, body)) => return (status, Json(body)).into_response(),
    };
    let (converted_dir, config_home) = match state.inner.dirs.read() {
        Ok(d) => (d.converted.clone(), d.config_home.clone()),
        Err(_) => return Json(json!({ "success": false, "error": "Workspace lock poisoned" })).into_response(),
    };
    match state
        .inner
        .convert_jobs
        .submit(params, converted_dir, config_home)
    {
        Ok(job_id) => Json(json!({ "success": true, "job_id": job_id })).into_response(),
        Err(msg) => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "success": false, "error": msg })),
        )
            .into_response(),
    }
}

/// `GET /api/convert/jobs/{job_id}` — returns current snapshot of a conversion job.
pub async fn read_convert_job(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> Json<Value> {
    Json(state.inner.convert_jobs.status(&job_id))
}

/// `POST /api/convert/jobs/{job_id}/cancel` — cancels a queued or running conversion job.
pub async fn cancel_convert_job(
    State(state): State<AppState>,
    AxumPath(job_id): AxumPath<String>,
) -> Json<Value> {
    Json(state.inner.convert_jobs.cancel(&job_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_media_tool_prefers_native_lib_ffmpeg_so() {
        let dir = tempfile::tempdir().unwrap();
        let fake_so = dir.path().join("libffmpeg.so");
        fs::write(&fake_so, b"ELF").unwrap();
        let found = resolve_media_tool(Some(dir.path()), "ffmpeg").unwrap();
        assert_eq!(found, fake_so);
    }

    #[test]
    fn split_name_handles_compound_archive_extensions() {
        assert_eq!(
            split_name_and_ext("archive.tar.gz"),
            ("archive".to_string(), "tar.gz".to_string())
        );
        assert_eq!(
            split_name_and_ext("notes.tar.bz2"),
            ("notes".to_string(), "tar.bz2".to_string())
        );
        assert_eq!(
            split_name_and_ext("photo.PNG"),
            ("photo".to_string(), "png".to_string())
        );
    }

    #[test]
    fn temp_file_guard_places_file_inside_config_home_and_cleans_up() {
        let cfg = tempfile::tempdir().unwrap();
        let path = {
            let guard = TempFileGuard::in_config(cfg.path(), "test_conv", "tmp").unwrap();
            assert!(guard.path.starts_with(cfg.path()));
            fs::write(&guard.path, b"abc").unwrap();
            assert!(guard.path.exists());
            guard.path.clone()
        };
        assert!(!path.exists());
    }

    #[test]
    fn sanitize_bitrate_rejects_flag_injection() {
        assert_eq!(sanitize_bitrate(Some("128k")), "128k");
        assert_eq!(sanitize_bitrate(Some("2M")), "2m");
        assert_eq!(sanitize_bitrate(Some("-c:v copy")), "192k");
        assert_eq!(sanitize_bitrate(None), "192k");
    }

    #[tokio::test]
    async fn multipart_bounded_reader_returns_413_when_exceeding_cap() {
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        async fn handler(mp: Multipart) -> Response {
            match parse_convert_multipart_bounded(mp, 64).await {
                Ok(_) => StatusCode::OK.into_response(),
                Err((st, body)) => (st, Json(body)).into_response(),
            }
        }

        let app = Router::new().route("/upload", post(handler));
        let boundary = "fastmojoboundary";
        let payload = "X".repeat(128);
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"big.txt\"\r\nContent-Type: text/plain\r\n\r\n{payload}\r\n--{boundary}--\r\n"
        );
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/upload")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[test]
    fn job_queue_cancel_marks_queued_job_cancelled_and_prevents_overwrite() {
        let queue = ConvertJobQueue::new();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let jid = "job123456789".to_string();
        {
            let mut store = queue.inner.lock().unwrap();
            store.order.push(jid.clone());
            store.jobs.insert(
                jid.clone(),
                JobRecord {
                    job_id: jid.clone(),
                    source_name: "demo.csv".to_string(),
                    status: "queued".to_string(),
                    progress: 10,
                    stage: "Queued".to_string(),
                    filename: None,
                    direction: None,
                    error: None,
                    cancelled: Arc::clone(&cancel_flag),
                },
            );
        }
        let cancelled = queue.cancel(&jid);
        assert_eq!(cancelled["success"], true);
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["progress"], 100);
        assert!(cancel_flag.load(Ordering::SeqCst));

        // Finishing worker MUST NOT overwrite "cancelled" back to "completed".
        queue.finish_job(
            &jid,
            &cancel_flag,
            json!({ "success": true, "filename": "demo.xlsx", "direction": "CSV → XLSX" }),
        );
        let after = queue.status(&jid);
        assert_eq!(after["status"], "cancelled");
        assert!(after["filename"].is_null());
    }

    #[test]
    fn job_panic_guard_marks_running_job_failed() {
        let queue = ConvertJobQueue::new();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let jid = "panicjob0001".to_string();
        {
            let mut store = queue.inner.lock().unwrap();
            store.order.push(jid.clone());
            store.jobs.insert(
                jid.clone(),
                JobRecord {
                    job_id: jid.clone(),
                    source_name: "bad.bin".to_string(),
                    status: "running".to_string(),
                    progress: 35,
                    stage: "Converting bad.bin…".to_string(),
                    filename: None,
                    direction: None,
                    error: None,
                    cancelled: Arc::clone(&cancel_flag),
                },
            );
        }
        {
            let _guard = JobPanicGuard {
                queue: queue.clone(),
                job_id: jid.clone(),
                cancel_flag: Arc::clone(&cancel_flag),
                finished: false,
            };
        }
        let status = queue.status(&jid);
        assert_eq!(status["status"], "failed");
        assert_eq!(status["progress"], 100);
        assert!(status["error"].as_str().unwrap().contains("panicked"));
    }

    #[tokio::test]
    async fn job_queue_rejects_when_active_capacity_saturated() {
        let queue = ConvertJobQueue::new();
        let cfg = tempfile::tempdir().unwrap();
        let cap = MAX_CONCURRENT_JOBS + MAX_PENDING_JOBS;
        {
            let mut store = queue.inner.lock().unwrap();
            for i in 0..cap {
                let jid = format!("active_{i:04}");
                store.order.push(jid.clone());
                store.jobs.insert(
                    jid.clone(),
                    JobRecord {
                        job_id: jid,
                        source_name: "a.csv".to_string(),
                        status: "running".to_string(),
                        progress: 35,
                        stage: "Running".to_string(),
                        filename: None,
                        direction: None,
                        error: None,
                        cancelled: Arc::new(AtomicBool::new(false)),
                    },
                );
            }
        }
        let err = queue
            .submit(
                ConvertRequestParams {
                    filename: "overflow.csv".to_string(),
                    content: b"a,b\n1,2\n".to_vec(),
                    target_format: Some("xlsx".to_string()),
                    quality: None,
                    scale: None,
                    bitrate: None,
                },
                cfg.path().to_path_buf(),
                cfg.path().to_path_buf(),
            )
            .unwrap_err();
        assert!(err.contains("queue is full"), "unexpected error: {err}");
    }

    #[test]
    fn decode_image_bounded_rejects_oversized_png_dimensions() {
        fn ieee_crc32(data: &[u8]) -> u32 {
            let mut crc: u32 = 0xFFFF_FFFF;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }

        // Valid PNG signature + 20000x20000 IHDR with genuine IEEE CRC32 + valid IEND.
        let mut ihdr_chunk = Vec::with_capacity(17);
        ihdr_chunk.extend_from_slice(b"IHDR");
        ihdr_chunk.extend_from_slice(&20_000u32.to_be_bytes());
        ihdr_chunk.extend_from_slice(&20_000u32.to_be_bytes());
        ihdr_chunk.extend_from_slice(&[8, 6, 0, 0, 0]);
        let ihdr_crc = ieee_crc32(&ihdr_chunk);

        let mut png = Vec::new();
        png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr_chunk);
        png.extend_from_slice(&ihdr_crc.to_be_bytes());
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&ieee_crc32(b"IEND").to_be_bytes());

        let err = decode_image_bounded(&png).unwrap_err();
        let err_l = err.to_ascii_lowercase();
        assert!(
            err_l.contains("dimension") || err_l.contains("limit") || err_l.contains("20000"),
            "expected dimension/limit error, got: {err}"
        );
    }

    #[test]
    fn pick_encoder_matches_exact_column_two_tokens_only() {
        let sample = "\
Encoders:
 V..... = Video
 A..... = Audio
 ------
 A....D vorbis               Vorbis (experimental)
 A..... libopus              Opus (fake description mentioning libmp3lame and libx264)
 V....D h264_mediacodec      H.264 Android MediaCodec
";
        // Must NOT match "vorbis" when requesting "libvorbis", and must select "libopus".
        assert_eq!(pick_encoder(sample, &["libvorbis", "libopus"]), Some("libopus"));
        // Must NOT match "libmp3lame" inside description text.
        assert_eq!(pick_encoder(sample, &["libmp3lame", "mp3_mf"]), None);
        // Must NOT match "libx264" inside description text, picking real column-2 encoder.
        assert_eq!(
            pick_encoder(sample, &["libx264", "libopenh264", "h264_mediacodec"]),
            Some("h264_mediacodec")
        );
    }

    #[test]
    fn extract_rtf_text_handles_malformed_escape_and_utf8_without_panic() {
        let out1 = extract_rtf_text(b"{\\rtf1\\'a\xc3\xa9 hello}");
        assert!(out1.contains("hello"));
        let out2 = extract_rtf_text(b"{\\rtf1\\\xc3\xa9 world}");
        assert!(out2.contains("world"));
    }

    #[tokio::test]
    async fn multipart_bounded_reader_rejects_duplicate_file_field() {
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        async fn handler(mp: Multipart) -> Response {
            match parse_convert_multipart_bounded(mp, 4_096).await {
                Ok(_) => StatusCode::OK.into_response(),
                Err((st, body)) => (st, Json(body)).into_response(),
            }
        }

        let app = Router::new().route("/upload", post(handler));
        let boundary = "dupboundary";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\r\nhello\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b.txt\"\r\n\r\nworld\r\n\
             --{boundary}--\r\n"
        );
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/upload")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }
}
