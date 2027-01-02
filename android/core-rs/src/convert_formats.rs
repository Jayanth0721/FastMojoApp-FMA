//! Format tables, limits, temp-file guard, and filename helpers for convert_docs_media.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{json, Map, Value};

use crate::config::safe_filename;
use crate::convert_data::{
    ARCHIVE_EXTENSIONS, ARCHIVE_WRITE_TARGETS, DATA_EXTENSIONS, SUBTITLE_EXTENSIONS,
};
use crate::system::config_temp_path;

pub const MAX_CONVERT_BYTES: usize = 250 * 1024 * 1024; // 250 MiB upload cap
pub(crate) const MAX_JOBS: usize = 120;
pub(crate) const MAX_CONCURRENT_JOBS: usize = 2;
pub(crate) const MAX_PENDING_JOBS: usize = 16;
pub(crate) const MAX_IMAGE_DIM: u32 = 8_192;
pub(crate) const MAX_IMAGE_ALLOC_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
pub(crate) const FFMPEG_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const FFMPEG_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const STDERR_CAP_BYTES: usize = 64 * 1024;
pub(crate) const STDOUT_CAP_BYTES: usize = 256 * 1024;
pub(crate) const EBOOK_EXTENSIONS: &[&str] = &["epub", "rtf"];
pub(crate) const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif", "apng", "ico"];
pub(crate) const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "wma",
];

static CONVERT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const SUPPORTED_FORMATS_TABLE: &[(&str, &[&str])] = &[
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

pub(crate) const DEFAULT_TARGETS_TABLE: &[(&str, &str)] = &[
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

pub(crate) struct TempFileGuard {
    pub(crate) path: PathBuf,
}

impl TempFileGuard {
    pub(crate) fn in_config(config_home: &Path, prefix: &str, ext: &str) -> Result<Self, String> {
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

pub(crate) fn validate_clean_filename(raw: &str) -> Result<String, StatusCode> {
    let clean = safe_filename(raw)?;
    if clean.starts_with('.') {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(clean)
}

pub(crate) fn split_name_and_ext(clean_name: &str) -> (String, String) {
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

pub(crate) fn supported_targets_for(src_ext: &str) -> Vec<&'static str> {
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

pub(crate) fn default_target_for(src_ext: &str) -> Option<&'static str> {
    let norm = src_ext.trim_start_matches('.').to_ascii_lowercase();
    DEFAULT_TARGETS_TABLE
        .iter()
        .find(|(k, _)| *k == norm)
        .map(|(_, v)| *v)
}

pub(crate) fn supported_formats_json() -> Value {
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

