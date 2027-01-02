//! Filesystem limits, extension tables, path/name validators, FsEntry, and MIME helpers
//! shared by s_manager.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::json;

pub const MAX_LIST_LIMIT: usize = 2000;
pub const DEFAULT_LIST_LIMIT: usize = 500;
pub(crate) const JOURNAL_LIMIT: usize = 100;
pub(crate) const MAX_TEXT_PREVIEW_BYTES: usize = 256 * 1024;
pub(crate) const MAX_FOLDER_SIZE_ENTRIES: usize = 50_000;
pub(crate) const THUMB_MIN_SIZE: usize = 48;
pub(crate) const THUMB_MAX_SIZE: usize = 1024;
pub(crate) const THUMB_DEFAULT_SIZE: usize = 256;
pub(crate) const THUMB_FFMPEG_TIMEOUT: Duration = Duration::from_millis(3500);

pub(crate) const VIDEO_EXTENSIONS: &[&str] = &["mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v", "ts", "mts", "m2ts", "3gp"];
pub(crate) const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma", "opus", "aiff", "amr"];
pub(crate) const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff", "tif", "heic", "avif", "ico", "jfif", "raw"];
pub(crate) const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "doc", "docx", "ppt", "pptx", "pps", "ppsx", "pptm", "xls", "xlsx", "txt", "md", "markdown", "rtf",
    "odt", "ods", "odp", "csv", "epub", "html", "htm",
];
pub(crate) const ARCHIVE_EXTENSIONS: &[&str] = &["zip", "7z", "rar", "tar", "gz", "bz2", "xz", "tgz", "iso"];

pub(crate) fn json_error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

// ---------------------------------------------------------------------------
// Path / name validation
// ---------------------------------------------------------------------------

/// Validates and normalizes an absolute user-supplied filesystem path.
/// Rejects empty paths, null bytes, relative paths and explicit `..` traversal segments.
pub fn validate_fs_path(raw: &str) -> Result<PathBuf, StatusCode> {
    if raw.contains('\0') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let text = raw.trim().trim_matches('"').trim();
    if text.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let candidate = PathBuf::from(text);
    if !candidate.is_absolute() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(candidate)
}

/// Validates a single new file/folder name (no separators, traversal, or Windows reserved names).
pub fn validate_entry_name(raw: &str) -> Result<String, StatusCode> {
    if raw.contains('\0') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let name = raw.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(StatusCode::BAD_REQUEST);
    }
    if name
        .chars()
        .any(|ch| (ch as u32) < 32 || ch as u32 == 127)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if cfg!(windows) {
        if name.ends_with('.') || name.ends_with(' ') {
            return Err(StatusCode::BAD_REQUEST);
        }
        if name
            .chars()
            .any(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit()
                && stem.as_bytes()[3] != b'0');
        if reserved {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(name.to_string())
}

// ---------------------------------------------------------------------------
// Entry metadata
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct FsEntry {
    pub id: String,
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub child_count: u64,
    pub modified_ms: u64,
    pub created_ms: u64,
    pub ext: String,
    pub kind: String,
    pub mime: String,
    pub hidden: bool,
    pub readonly: bool,
}

pub(crate) fn entry_kind(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "folder";
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        "video"
    } else if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        "audio"
    } else if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        "image"
    } else if ext == "pdf" {
        "pdf"
    } else if matches!(ext.as_str(), "md" | "markdown" | "txt") {
        "text"
    } else if ARCHIVE_EXTENSIONS.contains(&ext.as_str()) {
        "archive"
    } else {
        "file"
    }
}

pub(crate) fn mime_for(path: &Path, is_dir: bool) -> &'static str {
    if is_dir {
        return "inode/directory";
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" | "rs" | "py" | "toml" | "yaml" | "yml" | "ini" => "text/plain",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "tar" | "gz" | "tgz" | "xz" | "bz2" => "application/x-tar",
        _ => crate::media::media_mime_type(path),
    }
}

