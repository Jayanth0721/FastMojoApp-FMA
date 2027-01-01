//! Filesystem explorer core (Phase A) matching the desktop FastAPI `/api/fs/*` surface:
//! roots, paginated listing, stat, mkdir/rename/copy/move/delete, undo/redo journal, raw streaming
//! and bounded text previews for Quick Look.

use std::cmp::Ordering as CmpOrdering;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::system::AppState;

pub const MAX_LIST_LIMIT: usize = 2000;
pub const DEFAULT_LIST_LIMIT: usize = 500;
const JOURNAL_LIMIT: usize = 100;
const MAX_TEXT_PREVIEW_BYTES: usize = 256 * 1024;
const MAX_FOLDER_SIZE_ENTRIES: usize = 50_000;
const THUMB_MIN_SIZE: usize = 48;
const THUMB_MAX_SIZE: usize = 1024;
const THUMB_DEFAULT_SIZE: usize = 256;
const THUMB_FFMPEG_TIMEOUT: Duration = Duration::from_millis(3500);

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v", "ts", "mts", "m2ts", "3gp"];
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma", "opus", "aiff", "amr"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff", "tif", "heic", "avif", "ico", "jfif", "raw"];
const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "doc", "docx", "ppt", "pptx", "pps", "ppsx", "pptm", "xls", "xlsx", "txt", "md", "markdown", "rtf",
    "odt", "ods", "odp", "csv", "epub", "html", "htm",
];
const ARCHIVE_EXTENSIONS: &[&str] = &["zip", "7z", "rar", "tar", "gz", "bz2", "xz", "tgz", "iso"];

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

fn ms_from_time(t: Result<SystemTime, std::io::Error>) -> u64 {
    t.ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_hidden_name(name: &str, meta: Option<&fs::Metadata>) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if let Some(m) = meta {
            let attrs = m.file_attributes();
            if attrs & 0x2 != 0 || attrs & 0x4 != 0 {
                return true;
            }
        }
    }
    let _ = meta;
    false
}

fn entry_from_meta(path: &Path, meta: Option<&fs::Metadata>, is_dir: bool, is_symlink: bool) -> FsEntry {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    let size = if is_dir {
        0
    } else {
        meta.map(|m| m.len()).unwrap_or(0)
    };
    FsEntry {
        id: path.to_string_lossy().to_string(),
        path: path.to_string_lossy().to_string(),
        name: name.clone(),
        is_dir,
        is_symlink,
        size,
        child_count: 0,
        modified_ms: meta.map(|m| ms_from_time(m.modified())).unwrap_or(0),
        created_ms: meta.map(|m| ms_from_time(m.created())).unwrap_or(0),
        ext,
        kind: entry_kind(&name, is_dir).to_string(),
        mime: mime_for(path, is_dir).to_string(),
        hidden: is_hidden_name(&name, meta),
        readonly: meta.map(|m| m.permissions().readonly()).unwrap_or(false),
    }
}

// ---------------------------------------------------------------------------
// Listing / stat
// ---------------------------------------------------------------------------

fn natural_cmp(a: &str, b: &str) -> CmpOrdering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return CmpOrdering::Equal,
            (None, Some(_)) => return CmpOrdering::Less,
            (Some(_), None) => return CmpOrdering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(&c) = ia.peek() {
                    if c.is_ascii_digit() {
                        na.push(c);
                        ia.next();
                    } else {
                        break;
                    }
                }
                let mut nb = String::new();
                while let Some(&c) = ib.peek() {
                    if c.is_ascii_digit() {
                        nb.push(c);
                        ib.next();
                    } else {
                        break;
                    }
                }
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != CmpOrdering::Equal {
                    return ord;
                }
                let len_ord = na.len().cmp(&nb.len());
                if len_ord != CmpOrdering::Equal {
                    return len_ord;
                }
            }
            (Some(ca), Some(cb)) => {
                let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
                if ord != CmpOrdering::Equal {
                    return ord;
                }
                ia.next();
                ib.next();
            }
        }
    }
}

fn cmp_entries(a: &FsEntry, b: &FsEntry, sort: &str) -> CmpOrdering {
    match sort {
        "size" => a.size.cmp(&b.size),
        "modified" => a.modified_ms.cmp(&b.modified_ms),
        "type" | "kind" => a
            .ext
            .cmp(&b.ext)
            .then_with(|| natural_cmp(&a.name, &b.name)),
        _ => natural_cmp(&a.name, &b.name),
    }
}

/// Synchronous directory listing used by `GET /api/fs/list`.
pub fn list_directory_sync(
    raw_path: &str,
    sort: &str,
    order: &str,
    show_hidden: bool,
    cursor: Option<&str>,
    limit: usize,
) -> Result<Value, (StatusCode, String)> {
    if raw_path.contains("::") {
        return crate::fs_archives::list_archive(
            raw_path,
            sort,
            order,
            show_hidden,
            cursor,
            limit,
        );
    }
    let path = validate_fs_path(raw_path).map_err(|s| (s, "Invalid path".to_string()))?;
    let meta = fs::metadata(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (StatusCode::NOT_FOUND, "Folder not found".to_string())
        } else {
            (StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read folder: {e}"))
        }
    })?;
    if !meta.is_dir() {
        return Err((StatusCode::BAD_REQUEST, "Path is not a directory".to_string()));
    }
    let offset = match cursor {
        Some(c) if !c.trim().is_empty() => c
            .trim()
            .parse::<usize>()
            .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid cursor".to_string()))?,
        _ => 0,
    };
    let limit = limit.clamp(1, MAX_LIST_LIMIT);
    let sort_key = sort.to_ascii_lowercase();
    let descending = order.eq_ignore_ascii_case("desc");

    let rd = fs::read_dir(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            (StatusCode::FORBIDDEN, "Permission denied".to_string())
        } else {
            (StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read folder: {e}"))
        }
    })?;
    let mut folders: Vec<FsEntry> = Vec::new();
    let mut files: Vec<FsEntry> = Vec::new();
    for item in rd.flatten() {
        let entry_path = item.path();
        let file_type = match item.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        let is_link = file_type.is_symlink();
        let is_dir = if is_link {
            fs::metadata(&entry_path).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            file_type.is_dir()
        };
        let meta = fs::metadata(&entry_path).ok();
        let mut entry = entry_from_meta(&entry_path, meta.as_ref(), is_dir, is_link);
        if !show_hidden && entry.hidden {
            continue;
        }
        if is_dir {
            entry.child_count = direct_child_count(&entry_path);
        }
        if is_dir {
            folders.push(entry);
        } else {
            files.push(entry);
        }
    }
    folders.sort_by(|a, b| cmp_entries(a, b, &sort_key));
    files.sort_by(|a, b| cmp_entries(a, b, &sort_key));
    if descending {
        folders.reverse();
        files.reverse();
    }
    let mut all: Vec<FsEntry> = folders;
    all.extend(files);
    let total = all.len();
    let page: Vec<FsEntry> = all.into_iter().skip(offset).take(limit).collect();
    let next_cursor = if offset + limit < total {
        Value::String((offset + limit).to_string())
    } else {
        Value::Null
    };
    let parent = path
        .parent()
        .filter(|p| *p != path.as_path())
        .map(|p| p.to_string_lossy().to_string());
    Ok(json!({
        "path": path.to_string_lossy().to_string(),
        "parent": parent,
        "entries": page,
        "total": total,
        "next_cursor": next_cursor,
        "sort": if sort_key.is_empty() { "name".to_string() } else { sort_key },
        "order": if descending { "desc" } else { "asc" },
    }))
}

fn direct_child_count(path: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(path) else {
        return 0;
    };
    let mut child_count: u64 = 0;
    let mut seen: usize = 0;
    for _ in rd.flatten() {
        seen += 1;
        if seen >= MAX_FOLDER_SIZE_ENTRIES {
            return child_count;
        }
        child_count += 1;
    }
    child_count
}

fn folder_stats(path: &Path, recursive: bool) -> (u64, u64) {
    let mut child_count: u64 = 0;
    let mut total_size: u64 = 0;
    let mut seen: usize = 0;
    let mut stack: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(current) = stack.pop() {
        let is_root = current == path;
        let Ok(rd) = fs::read_dir(&current) else { continue };
        for item in rd.flatten() {
            seen += 1;
            if seen >= MAX_FOLDER_SIZE_ENTRIES {
                return (child_count, total_size);
            }
            if is_root {
                child_count += 1;
            }
            if !recursive {
                continue;
            }
            let Ok(ft) = item.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(item.path());
            } else if let Ok(m) = item.metadata() {
                total_size = total_size.saturating_add(m.len());
            }
        }
        if !recursive {
            break;
        }
    }
    (child_count, total_size)
}

/// Synchronous stat used by `GET /api/fs/stat`.
pub fn stat_path_sync(raw_path: &str, recursive: bool) -> Result<Value, (StatusCode, String)> {
    if raw_path.contains("::") {
        return crate::fs_archives::stat_archive_entry(raw_path, recursive);
    }
    let path = validate_fs_path(raw_path).map_err(|s| (s, "Invalid path".to_string()))?;
    let meta = fs::metadata(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (StatusCode::NOT_FOUND, "Path not found".to_string())
        } else if e.kind() == std::io::ErrorKind::PermissionDenied {
            (StatusCode::FORBIDDEN, "Permission denied".to_string())
        } else {
            (StatusCode::SERVICE_UNAVAILABLE, format!("Cannot stat path: {e}"))
        }
    })?;
    let is_link = fs::symlink_metadata(&path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let is_dir = meta.is_dir();
    let mut entry = entry_from_meta(&path, Some(&meta), is_dir, is_link);
    let accessed_ms = ms_from_time(meta.accessed());
    if is_dir {
        let (child_count, size) = folder_stats(&path, recursive);
        entry.size = if recursive { size } else { 0 };
        let mut v = serde_json::to_value(&entry).unwrap_or_else(|_| json!({}));
        if let Some(obj) = v.as_object_mut() {
            obj.insert("child_count".into(), json!(child_count));
            obj.insert("recursive_size".into(), json!(recursive));
            obj.insert("accessed_ms".into(), json!(accessed_ms));
        }
        Ok(v)
    } else {
        let mut v = serde_json::to_value(&entry).unwrap_or_else(|_| json!({}));
        if let Some(obj) = v.as_object_mut() {
            obj.insert("child_count".into(), json!(0));
            obj.insert("recursive_size".into(), json!(false));
            obj.insert("accessed_ms".into(), json!(accessed_ms));
        }
        Ok(v)
    }
}

// ---------------------------------------------------------------------------
// Journal (undo / redo)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct TrashItem {
    pub(crate) path: String,
    pub(crate) stored: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct JournalOp {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) pairs: Vec<(String, String)>,
    #[serde(default)]
    pub(crate) created: Vec<String>,
    #[serde(default)]
    pub(crate) items: Vec<TrashItem>,
    #[serde(default)]
    pub(crate) undo_trash: Vec<TrashItem>,
    #[serde(default)]
    pub(crate) archive: String,
    #[serde(default)]
    pub(crate) sources: Vec<String>,
}

#[derive(Default)]
struct Journal {
    undo: Vec<JournalOp>,
    redo: Vec<JournalOp>,
}

static JOURNAL: OnceLock<Mutex<Journal>> = OnceLock::new();
static OP_SEQ: AtomicU64 = AtomicU64::new(1);

fn journal() -> &'static Mutex<Journal> {
    JOURNAL.get_or_init(|| Mutex::new(Journal::default()))
}

fn next_op_id() -> String {
    let seq = OP_SEQ.fetch_add(1, Ordering::SeqCst);
    format!("op{seq:08x}")
}

pub(crate) fn journal_public() -> Value {
    let guard = journal().lock().unwrap_or_else(|e| e.into_inner());
    json!({
        "can_undo": !guard.undo.is_empty(),
        "can_redo": !guard.redo.is_empty(),
        "undo_count": guard.undo.len(),
        "redo_count": guard.redo.len(),
        "undo_label": guard.undo.last().map(|o| o.label.clone()),
        "redo_label": guard.redo.last().map(|o| o.label.clone()),
    })
}

pub(crate) fn with_journal(mut value: Value) -> Value {
    let j = journal_public();
    if let (Some(obj), Some(jobj)) = (value.as_object_mut(), j.as_object()) {
        for (k, v) in jobj {
            obj.insert(k.clone(), v.clone());
        }
    }
    value
}

pub(crate) fn push_journal(op: JournalOp) {
    let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
    guard.undo.push(op);
    if guard.undo.len() > JOURNAL_LIMIT {
        let excess = guard.undo.len() - JOURNAL_LIMIT;
        guard.undo.drain(0..excess);
    }
    guard.redo.clear();
}

/// Test helper: clear undo/redo stacks.
pub fn reset_journal() {
    let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
    guard.undo.clear();
    guard.redo.clear();
}

// ---------------------------------------------------------------------------
// Trash (internal app-managed trash for Android/core parity; undoable)
// ---------------------------------------------------------------------------

fn trash_dir(state: &AppState) -> Result<PathBuf, (StatusCode, String)> {
    let dirs = state
        .inner
        .dirs
        .read()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned".to_string()))?;
    let dir = dirs.config_home.join(".fma_trash");
    fs::create_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Cannot create trash: {e}")))?;
    Ok(dir)
}

pub(crate) fn trash_paths(state: &AppState, targets: &[PathBuf]) -> Result<Vec<TrashItem>, (StatusCode, String)> {
    let dir = trash_dir(state)?;
    let mut moved: Vec<TrashItem> = Vec::new();
    for target in targets {
        let seq = OP_SEQ.fetch_add(1, Ordering::SeqCst);
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "item".to_string());
        let stored = dir.join(format!("{seq:08x}__{name}"));
        if let Err(e) = move_path(target, &stored) {
            for item in &moved {
                let _ = move_path(Path::new(&item.stored), Path::new(&item.path));
            }
            return Err((StatusCode::BAD_REQUEST, format!("Delete failed: {e}")));
        }
        moved.push(TrashItem {
            path: target.to_string_lossy().to_string(),
            stored: stored.to_string_lossy().to_string(),
        });
    }
    Ok(moved)
}

pub(crate) fn restore_trash(items: &[TrashItem]) -> Result<(), (StatusCode, String)> {
    for item in items {
        let stored = PathBuf::from(&item.stored);
        let original = PathBuf::from(&item.path);
        if !stored.exists() && fs::symlink_metadata(&stored).is_err() {
            return Err((StatusCode::CONFLICT, format!("Trashed item missing: {}", original.display())));
        }
        if original.exists() || fs::symlink_metadata(&original).is_ok() {
            return Err((StatusCode::CONFLICT, format!("Original location is occupied: {}", original.display())));
        }
        if let Some(parent) = original.parent() {
            let _ = fs::create_dir_all(parent);
        }
        move_path(&stored, &original).map_err(|e| (StatusCode::CONFLICT, format!("Restore failed: {e}")))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Copy / move primitives
// ---------------------------------------------------------------------------

pub(crate) fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return fs::copy(src, dst).map(|_| ());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for item in fs::read_dir(src)? {
            let item = item?;
            copy_recursive(&item.path(), &dst.join(item.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

pub(crate) fn remove_any(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub(crate) fn move_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_recursive(src, dst)?;
            remove_any(src)
        }
    }
}

pub(crate) fn new_op(kind: &str, label: String) -> JournalOp {
    JournalOp {
        id: next_op_id(),
        kind: kind.to_string(),
        label,
        ..Default::default()
    }
}

fn validate_transfer(
    sources: &[String],
    dest_raw: &str,
) -> Result<(PathBuf, Vec<(PathBuf, PathBuf)>), (StatusCode, String)> {
    if sources.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No source paths provided".to_string()));
    }
    let dest = validate_fs_path(dest_raw).map_err(|s| (s, "Invalid destination path".to_string()))?;
    if !dest.is_dir() {
        return Err((StatusCode::NOT_FOUND, "Destination folder not found".to_string()));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    for raw in sources {
        let src = validate_fs_path(raw).map_err(|s| (s, "Invalid source path".to_string()))?;
        if !src.exists() && fs::symlink_metadata(&src).is_err() {
            return Err((StatusCode::NOT_FOUND, format!("Source not found: {}", src.display())));
        }
        if src.parent().is_none() {
            return Err((StatusCode::BAD_REQUEST, "Cannot copy or move a drive root".to_string()));
        }
        let key = src.to_string_lossy().to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if src.is_dir() && dest.starts_with(&src) {
            return Err((StatusCode::BAD_REQUEST, "Cannot copy or move a folder into itself".to_string()));
        }
        let name = src
            .file_name()
            .ok_or_else(|| (StatusCode::BAD_REQUEST, "Invalid source name".to_string()))?;
        let target = dest.join(name);
        if target.exists() || fs::symlink_metadata(&target).is_ok() {
            return Err((StatusCode::CONFLICT, format!("Destination already exists: {}", name.to_string_lossy())));
        }
        pairs.push((src, target));
    }
    Ok((dest, pairs))
}

pub fn copy_paths_sync(sources: &[String], dest_raw: &str) -> Result<Value, (StatusCode, String)> {
    let (_dest, pairs) = validate_transfer(sources, dest_raw)?;
    let mut done: Vec<(String, String)> = Vec::new();
    for (src, target) in &pairs {
        if let Err(e) = copy_recursive(src, target) {
            for (_, created) in &done {
                let _ = remove_any(Path::new(created));
            }
            return Err((StatusCode::BAD_REQUEST, format!("Copy failed: {e}")));
        }
        done.push((src.to_string_lossy().to_string(), target.to_string_lossy().to_string()));
    }
    let count = done.len();
    let changed: Vec<String> = done.iter().map(|(_, t)| t.clone()).collect();
    let mut op = new_op("copy", format!("Copy {count} item{}", if count == 1 { "" } else { "s" }));
    op.pairs = done.clone();
    push_journal(op);
    crate::fs_index::notify_paths_changed(&changed);
    Ok(with_journal(json!({
        "success": true,
        "count": count,
        "pairs": done,
    })))
}

pub fn move_paths_sync(sources: &[String], dest_raw: &str) -> Result<Value, (StatusCode, String)> {
    let (_dest, pairs) = validate_transfer(sources, dest_raw)?;
    let mut done: Vec<(String, String)> = Vec::new();
    for (src, target) in &pairs {
        if let Err(e) = move_path(src, target) {
            for (original, moved) in &done {
                let _ = move_path(Path::new(moved), Path::new(original));
            }
            return Err((StatusCode::BAD_REQUEST, format!("Move failed: {e}")));
        }
        done.push((src.to_string_lossy().to_string(), target.to_string_lossy().to_string()));
    }
    let count = done.len();
    let changed: Vec<String> = done
        .iter()
        .flat_map(|(s, t)| [s.clone(), t.clone()])
        .collect();
    let mut op = new_op("move", format!("Move {count} item{}", if count == 1 { "" } else { "s" }));
    op.pairs = done.clone();
    push_journal(op);
    crate::fs_index::notify_paths_changed(&changed);
    Ok(with_journal(json!({
        "success": true,
        "count": count,
        "pairs": done,
    })))
}

pub fn make_directory_sync(parent_raw: &str, name_raw: &str) -> Result<Value, (StatusCode, String)> {
    let parent = validate_fs_path(parent_raw).map_err(|s| (s, "Invalid parent path".to_string()))?;
    let name = validate_entry_name(name_raw).map_err(|s| (s, "Invalid name".to_string()))?;
    if !parent.is_dir() {
        return Err((StatusCode::NOT_FOUND, "Parent folder not found".to_string()));
    }
    let target = parent.join(&name);
    if target.exists() || fs::symlink_metadata(&target).is_ok() {
        return Err((StatusCode::CONFLICT, format!("An item named '{name}' already exists")));
    }
    fs::create_dir(&target).map_err(|e| (StatusCode::BAD_REQUEST, format!("Cannot create folder: {e}")))?;
    let meta = fs::metadata(&target).ok();
    let entry = entry_from_meta(&target, meta.as_ref(), true, false);
    let mut op = new_op("mkdir", format!("New folder {name}"));
    op.created = vec![target.to_string_lossy().to_string()];
    push_journal(op);
    crate::fs_index::notify_paths_changed(&[target.to_string_lossy().to_string()]);
    let mut v = serde_json::to_value(&entry).unwrap_or_else(|_| json!({}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("success".into(), json!(true));
    }
    Ok(with_journal(v))
}

pub fn rename_path_sync(raw_path: &str, new_name_raw: &str) -> Result<Value, (StatusCode, String)> {
    let path = validate_fs_path(raw_path).map_err(|s| (s, "Invalid path".to_string()))?;
    let new_name = validate_entry_name(new_name_raw).map_err(|s| (s, "Invalid name".to_string()))?;
    if !path.exists() && fs::symlink_metadata(&path).is_err() {
        return Err((StatusCode::NOT_FOUND, "Item not found".to_string()));
    }
    let Some(parent) = path.parent() else {
        return Err((StatusCode::BAD_REQUEST, "Cannot rename a drive root".to_string()));
    };
    let target = parent.join(&new_name);
    let same = target.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
    if !same && (target.exists() || fs::symlink_metadata(&target).is_ok()) {
        return Err((StatusCode::CONFLICT, format!("An item named '{new_name}' already exists")));
    }
    if target != path {
        fs::rename(&path, &target).map_err(|e| (StatusCode::BAD_REQUEST, format!("Cannot rename: {e}")))?;
        let mut op = new_op(
            "rename",
            format!(
                "Rename {} to {new_name}",
                path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
            ),
        );
        op.pairs = vec![(path.to_string_lossy().to_string(), target.to_string_lossy().to_string())];
        push_journal(op);
        crate::fs_index::notify_paths_changed(&[
            path.to_string_lossy().to_string(),
            target.to_string_lossy().to_string(),
        ]);
    }
    let meta = fs::metadata(&target).ok();
    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
    let is_link = fs::symlink_metadata(&target).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    let entry = entry_from_meta(&target, meta.as_ref(), is_dir, is_link);
    let mut v = serde_json::to_value(&entry).unwrap_or_else(|_| json!({}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("success".into(), json!(true));
    }
    Ok(with_journal(v))
}

pub fn delete_paths_sync(
    state: &AppState,
    paths: &[String],
    trash: bool,
) -> Result<Value, (StatusCode, String)> {
    if paths.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No paths provided".to_string()));
    }
    let mut targets: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in paths {
        let p = validate_fs_path(raw).map_err(|s| (s, "Invalid path".to_string()))?;
        if p.parent().is_none() {
            return Err((StatusCode::BAD_REQUEST, "Cannot delete a drive root".to_string()));
        }
        if !p.exists() && fs::symlink_metadata(&p).is_err() {
            return Err((StatusCode::NOT_FOUND, format!("Item not found: {}", p.display())));
        }
        let key = p.to_string_lossy().to_lowercase();
        if seen.insert(key) {
            targets.push(p);
        }
    }
    if trash {
        let items = trash_paths(state, &targets)?;
        let count = items.len();
        let mut op = new_op("trash", format!("Delete {count} item{}", if count == 1 { "" } else { "s" }));
        op.items = items.clone();
        push_journal(op);
        let changed: Vec<String> = targets.iter().map(|p| p.to_string_lossy().to_string()).collect();
        crate::fs_index::notify_paths_changed(&changed);
        crate::media::notify_local_media_scanner(state, &changed);
        Ok(with_journal(json!({
            "success": true,
            "count": count,
            "trashed": true,
            "items": items.iter().map(|i| i.path.clone()).collect::<Vec<_>>(),
        })))
    } else {
        for p in &targets {
            remove_any(p).map_err(|e| (StatusCode::BAD_REQUEST, format!("Delete failed: {e}")))?;
        }
        let changed: Vec<String> = targets.iter().map(|p| p.to_string_lossy().to_string()).collect();
        crate::fs_index::notify_paths_changed(&changed);
        crate::media::notify_local_media_scanner(state, &changed);
        Ok(with_journal(json!({
            "success": true,
            "count": targets.len(),
            "trashed": false,
            "items": targets.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
        })))
    }
}

fn apply_op(state: &AppState, op: &mut JournalOp, reverse: bool) -> Result<(), (StatusCode, String)> {
    match op.kind.as_str() {
        "rename" | "move" | "copy" => {
            if reverse {
                if op.kind == "copy" {
                    let existing: Vec<PathBuf> = op
                        .pairs
                        .iter()
                        .map(|(_, dst)| PathBuf::from(dst))
                        .filter(|dst| dst.exists() || fs::symlink_metadata(dst).is_ok())
                        .collect();
                    if !existing.is_empty() {
                        op.undo_trash = trash_paths(state, &existing)?;
                    }
                } else {
                    for (original, moved) in &op.pairs {
                        let dst = Path::new(moved);
                        let src = Path::new(original);
                        if !dst.exists() && fs::symlink_metadata(dst).is_err() {
                            return Err((StatusCode::CONFLICT, format!("Cannot undo: missing {}", dst.display())));
                        }
                        if src.exists() || fs::symlink_metadata(src).is_ok() {
                            return Err((StatusCode::CONFLICT, format!("Cannot undo: {} already exists at original location", src.display())));
                        }
                        if let Some(parent) = src.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        move_path(dst, src).map_err(|e| (StatusCode::CONFLICT, format!("Undo failed: {e}")))?;
                    }
                }
            } else if op.kind == "copy" {
                if !op.undo_trash.is_empty() {
                    restore_trash(&op.undo_trash)?;
                    op.undo_trash.clear();
                } else {
                    for (src_s, dst_s) in &op.pairs {
                        let src = Path::new(src_s);
                        let dst = Path::new(dst_s);
                        if !src.exists() {
                            return Err((StatusCode::CONFLICT, format!("Cannot redo: source missing {}", src.display())));
                        }
                        if dst.exists() || fs::symlink_metadata(dst).is_ok() {
                            return Err((StatusCode::CONFLICT, format!("Cannot redo: destination exists {}", dst.display())));
                        }
                        copy_recursive(src, dst).map_err(|e| (StatusCode::CONFLICT, format!("Redo failed: {e}")))?;
                    }
                }
            } else {
                for (original, moved) in &op.pairs {
                    let src = Path::new(original);
                    let dst = Path::new(moved);
                    if !src.exists() && fs::symlink_metadata(src).is_err() {
                        return Err((StatusCode::CONFLICT, format!("Cannot redo: missing {}", src.display())));
                    }
                    if dst.exists() || fs::symlink_metadata(dst).is_ok() {
                        return Err((StatusCode::CONFLICT, format!("Cannot redo: destination exists {}", dst.display())));
                    }
                    if let Some(parent) = dst.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    move_path(src, dst).map_err(|e| (StatusCode::CONFLICT, format!("Redo failed: {e}")))?;
                }
            }
            // Notify Android media scanner of moved/copied/renamed paths so Gallery
            // drops stale thumbnails and picks up new locations.
            let changed: Vec<String> = op.pairs.iter().flat_map(|(a, b)| [a.clone(), b.clone()]).collect();
            if !changed.is_empty() {
                crate::media::notify_local_media_scanner(state, &changed);
            }
        }
        "archive" => {
            let archive = Path::new(&op.archive);
            if reverse {
                if archive.exists() || fs::symlink_metadata(archive).is_ok() {
                    op.undo_trash = trash_paths(state, &[archive.to_path_buf()])?;
                } else {
                    return Err((StatusCode::CONFLICT, format!("Cannot undo: archive missing {}", archive.display())));
                }
            } else if !op.undo_trash.is_empty() {
                restore_trash(&op.undo_trash)?;
                op.undo_trash.clear();
            } else {
                for s in &op.sources {
                    if !Path::new(s).exists() {
                        return Err((StatusCode::CONFLICT, format!("Cannot redo: source missing {s}")));
                    }
                }
                if archive.exists() || fs::symlink_metadata(archive).is_ok() {
                    return Err((StatusCode::CONFLICT, "Cannot redo: destination exists".to_string()));
                }
                let sources: Vec<PathBuf> = op.sources.iter().map(PathBuf::from).collect();
                crate::fs_jobs::write_zip_archive(&sources, archive)
                    .map_err(|e| (StatusCode::CONFLICT, format!("Redo failed: {e}")))?;
            }
        }
        "mkdir" => {
            for created in &op.created {
                let p = Path::new(created);
                if reverse {
                    if !p.exists() {
                        continue;
                    }
                    let empty = fs::read_dir(p).map(|mut it| it.next().is_none()).unwrap_or(false);
                    if !empty {
                        return Err((StatusCode::CONFLICT, format!("Cannot undo: folder '{}' is not empty", p.display())));
                    }
                    fs::remove_dir(p).map_err(|e| (StatusCode::CONFLICT, format!("Undo failed: {e}")))?;
                } else {
                    fs::create_dir_all(p).map_err(|e| (StatusCode::CONFLICT, format!("Redo failed: {e}")))?;
                }
            }
        }
        "trash" => {
            if reverse {
                restore_trash(&op.items)?;
            } else {
                let existing: Vec<PathBuf> = op
                    .items
                    .iter()
                    .map(|it| PathBuf::from(&it.path))
                    .filter(|p| p.exists() || fs::symlink_metadata(p).is_ok())
                    .collect();
                if existing.len() != op.items.len() {
                    return Err((StatusCode::CONFLICT, "Cannot redo delete: an item is missing".to_string()));
                }
                op.items = trash_paths(state, &existing)?;
            }
        }
        other => {
            return Err((StatusCode::BAD_REQUEST, format!("Unsupported undo operation: {other}")));
        }
    }
    Ok(())
}

fn op_index_paths(op: &JournalOp) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (a, b) in &op.pairs {
        out.push(a.clone());
        out.push(b.clone());
    }
    out.extend(op.created.iter().cloned());
    for it in &op.items {
        out.push(it.path.clone());
    }
    for it in &op.undo_trash {
        out.push(it.path.clone());
    }
    if !op.archive.is_empty() {
        out.push(op.archive.clone());
    }
    out.extend(op.sources.iter().cloned());
    out
}

pub fn undo_last_sync(state: &AppState) -> Result<Value, (StatusCode, String)> {
    let mut op = {
        let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        guard
            .undo
            .pop()
            .ok_or_else(|| (StatusCode::CONFLICT, "Nothing to undo".to_string()))?
    };
    if let Err(err) = apply_op(state, &mut op, true) {
        let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        guard.undo.push(op);
        return Err(err);
    }
    let (action, label) = (op.kind.clone(), op.label.clone());
    let changed = op_index_paths(&op);
    {
        let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        guard.redo.push(op);
    }
    crate::fs_index::notify_paths_changed(&changed);
    crate::media::notify_local_media_scanner(state, &changed);
    Ok(with_journal(json!({ "success": true, "action": action, "label": label })))
}

pub fn redo_last_sync(state: &AppState) -> Result<Value, (StatusCode, String)> {
    let mut op = {
        let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        guard
            .redo
            .pop()
            .ok_or_else(|| (StatusCode::CONFLICT, "Nothing to redo".to_string()))?
    };
    if let Err(err) = apply_op(state, &mut op, false) {
        let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        guard.redo.push(op);
        return Err(err);
    }
    let (action, label) = (op.kind.clone(), op.label.clone());
    let changed = op_index_paths(&op);
    {
        let mut guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        guard.undo.push(op);
    }
    crate::fs_index::notify_paths_changed(&changed);
    crate::media::notify_local_media_scanner(state, &changed);
    Ok(with_journal(json!({ "success": true, "action": action, "label": label })))
}

// ---------------------------------------------------------------------------
// Roots / places
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn disk_usage(path: &str) -> (Option<u64>, Option<u64>) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_available = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_available,
            &mut total,
            &mut total_free,
        )
    };
    if ok != 0 && total > 0 {
        (Some(total), Some(total_free))
    } else {
        (None, None)
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn disk_usage(path: &str) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_ulong};

    unsafe extern "C" {
        fn statvfs(path: *const c_char, buf: *mut c_ulong) -> i32;
    }

    let Ok(cpath) = CString::new(path) else {
        return (None, None);
    };
    // Linux/Android `struct statvfs` starts with unsigned long fields
    // f_bsize, f_frsize, f_blocks, f_bfree, f_bavail. Use an oversized
    // aligned buffer so the full struct write stays in bounds.
    let mut buf = [0 as c_ulong; 32];
    let rc = unsafe { statvfs(cpath.as_ptr(), buf.as_mut_ptr()) };
    if rc != 0 {
        return (None, None);
    }
    let block_size = if buf[1] > 0 { buf[1] as u64 } else { buf[0] as u64 };
    let total = (buf[2] as u64).saturating_mul(block_size);
    let free = (buf[3] as u64).saturating_mul(block_size);
    if total > 0 {
        (Some(total), Some(free))
    } else {
        (None, None)
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
fn disk_usage(_path: &str) -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// `GET /api/fs/roots`: drives/mounts, user folders, workspace folders and pinned media roots.
pub async fn fs_roots(State(state): State<AppState>) -> Response {
    let dirs = match state.inner.dirs.read() {
        Ok(d) => d.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let settings = state.inner.settings.read().ok().map(|s| s.clone());
    let mut roots: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |entry: Value| {
        let path = entry.get("path").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
        if seen.insert(path) {
            roots.push(entry);
        }
    };

    // 1. Drives / mounts
    if cfg!(windows) {
        for letter in b'A'..=b'Z' {
            let drive = format!("{}:\\", letter as char);
            if Path::new(&drive).exists() {
                let (total, free) = disk_usage(&drive);
                add(json!({
                    "id": format!("drive:{}", letter as char),
                    "name": format!("{}: (Drive)", letter as char),
                    "path": drive,
                    "kind": "drive",
                    "total_bytes": total,
                    "free_bytes": free,
                }));
            }
        }
    } else {
        let mut added_android_internal = false;
        if cfg!(target_os = "android") {
            for candidate in ["/storage/emulated/0", "/sdcard"] {
                let (total, free) = disk_usage(candidate);
                if let Some(t) = total {
                    if t > 0 {
                        add(json!({
                            "id": "drive:internal",
                            "name": "Internal Storage",
                            "path": candidate,
                            "kind": "drive",
                            "total_bytes": total,
                            "free_bytes": free,
                        }));
                        added_android_internal = true;
                        break;
                    }
                }
            }
            // Auto-detect removable SD cards and USB OTG drives under /storage/<volume-id>.
            if let Ok(rd) = fs::read_dir("/storage") {
                let mut vols: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                vols.sort();
                for vol in vols {
                    let vname = vol
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let vlow = vname.to_ascii_lowercase();
                    if vname.is_empty()
                        || vlow == "emulated"
                        || vlow == "self"
                        || vlow == "obb"
                        || vlow.contains("emulated")
                    {
                        continue;
                    }
                    let vpath = vol.to_string_lossy().to_string();
                    let (total, free) = disk_usage(&vpath);
                    if total.unwrap_or(0) > 0 {
                        add(json!({
                            "id": format!("drive:ext:{vname}"),
                            "name": format!("SD / USB ({vname})"),
                            "path": vpath,
                            "kind": "drive",
                            "total_bytes": total,
                            "free_bytes": free,
                        }));
                    }
                }
            }
        }
        if !added_android_internal {
            let (root_total, root_free) = disk_usage("/");
            add(json!({
                "id": "drive:root",
                "name": "/",
                "path": "/",
                "kind": "drive",
                "total_bytes": root_total,
                "free_bytes": root_free,
            }));
        }
        if !cfg!(target_os = "android") {
            for mount_base in ["/mnt", "/media", "/storage", "/Volumes"] {
                if let Ok(rd) = fs::read_dir(mount_base) {
                    let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                    names.sort();
                    for mount in names {
                        let name = mount
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let mount_path = mount.to_string_lossy().to_string();
                        let (total, free) = disk_usage(&mount_path);
                        add(json!({
                            "id": format!("mount:{}", mount.display()),
                            "name": name,
                            "path": mount_path,
                            "kind": "drive",
                            "total_bytes": total,
                            "free_bytes": free,
                        }));
                    }
                }
            }
        }
    }

    // 2. User folders
    if let Some(home) = home_dir() {
        for (label, folder) in [
            ("Home", None),
            ("Desktop", Some("Desktop")),
            ("Documents", Some("Documents")),
            ("Downloads", Some("Downloads")),
            ("Pictures", Some("Pictures")),
            ("Music", Some("Music")),
            ("Videos", Some("Videos")),
        ] {
            let target = match folder {
                Some(name) => home.join(name),
                None => home.clone(),
            };
            if target.is_dir() {
                add(json!({
                    "id": format!("user:{}", folder.unwrap_or("home").to_lowercase()),
                    "name": label,
                    "path": target.to_string_lossy().to_string(),
                    "kind": "user",
                }));
            }
        }
    }

    // 3. FastMojoApp workspaces
    for (label, id, path) in [
        ("Workspace", "workspace:root", &dirs.root),
        ("Vault", "workspace:vault", &dirs.vault),
        ("Uploads", "workspace:uploads", &dirs.uploads),
        ("Converted", "workspace:converted", &dirs.converted),
    ] {
        if path.is_dir() {
            add(json!({
                "id": id,
                "name": label,
                "path": path.to_string_lossy().to_string(),
                "kind": "workspace",
            }));
        }
    }

    // 4. User-added local media roots
    if let Some(settings) = settings {
        for raw in settings.local_media_roots {
            let p = PathBuf::from(raw.trim());
            if p.is_dir() {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.to_string_lossy().to_string());
                add(json!({
                    "id": format!("pinned:{}", p.display()),
                    "name": name,
                    "path": p.to_string_lossy().to_string(),
                    "kind": "pinned",
                }));
            }
        }
    }

    // 5. Configured WebDAV NAS shares (`nas://<provider>/`, resolved by cloud.rs)
    for root in crate::cloud::nas_share_roots(&dirs.config_home) {
        add(root);
    }

    let default_path = if cfg!(target_os = "android") && Path::new("/storage/emulated/0").is_dir() {
        "/storage/emulated/0".to_string()
    } else if dirs.root.is_dir() {
        dirs.root.to_string_lossy().to_string()
    } else {
        home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| "/".to_string())
    };
    let home = home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_default();
    Json(json!({ "roots": roots, "home": home, "default_path": default_path })).into_response()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn device_category_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension().and_then(|s| s.to_str())?.to_ascii_lowercase();
    let ext = ext.as_str();
    if VIDEO_EXTENSIONS.contains(&ext) {
        Some("video")
    } else if AUDIO_EXTENSIONS.contains(&ext) {
        Some("audio")
    } else if IMAGE_EXTENSIONS.contains(&ext) {
        Some("image")
    } else if DOCUMENT_EXTENSIONS.contains(&ext) {
        Some("document")
    } else {
        None
    }
}

fn device_category_roots(extra_roots: &[String]) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "android") {
        for base in ["/storage/emulated/0", "/sdcard"] {
            let root = Path::new(base);
            if !root.is_dir() {
                continue;
            }
            for sub in [
                "DCIM",
                "Pictures",
                "Movies",
                "Music",
                "Documents",
                "Download",
                "Downloads",
                "Audio",
                "Podcasts",
                "Ringtones",
                "Audiobooks",
                "Android/media",
            ] {
                let p = root.join(sub);
                if p.is_dir() {
                    candidates.push(p);
                }
            }
        }
    }
    if let Some(home) = home_dir() {
        for name in ["Pictures", "Videos", "Music", "Documents", "Downloads", "Desktop", "OneDrive"] {
            let p = home.join(name);
            if p.is_dir() {
                candidates.push(p);
            }
        }
    }
    for raw in extra_roots {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                candidates.push(p);
            }
        }
    }
    let mut resolved: Vec<PathBuf> = Vec::new();
    for c in candidates {
        let r = fs::canonicalize(&c).unwrap_or(c);
        if !resolved.iter().any(|x| x == &r) {
            resolved.push(r);
        }
    }
    let all = resolved.clone();
    resolved.retain(|r| !all.iter().any(|other| other != r && r.starts_with(other)));
    resolved
}

fn device_category_counts_sync(extra_roots: &[String]) -> Value {
    const MAX_FILES: usize = 20_000;
    const MAX_DEPTH: usize = 6;
    const SKIP: &[&str] = &[
        ".git", ".venv", "node_modules", "__pycache__", ".cache", "target",
        "AppData", "$RECYCLE.BIN", "System Volume Information",
    ];
    let mut image = (0usize, 0u64);
    let mut video = (0usize, 0u64);
    let mut audio = (0usize, 0u64);
    let mut document = (0usize, 0u64);
    let mut scanned = 0usize;
    let mut truncated = false;

    'roots: for root in device_category_roots(extra_roots) {
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if scanned >= MAX_FILES {
                    truncated = true;
                    break 'roots;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || SKIP.contains(&name.as_str()) {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    if depth < MAX_DEPTH {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                scanned += 1;
                let Some(cat) = device_category_for_path(&path) else {
                    continue;
                };
                let size = meta.len();
                let slot = match cat {
                    "image" => &mut image,
                    "video" => &mut video,
                    "audio" => &mut audio,
                    _ => &mut document,
                };
                slot.0 += 1;
                slot.1 = slot.1.saturating_add(size);
            }
        }
    }

    json!({
        "image": { "count": image.0, "bytes": image.1 },
        "video": { "count": video.0, "bytes": video.1 },
        "audio": { "count": audio.0, "bytes": audio.1 },
        "document": { "count": document.0, "bytes": document.1 },
        "scanned_files": scanned,
        "truncated": truncated,
    })
}

/// `GET /api/fs/category-counts`: device-wide photo/video/audio/document totals from user folders.
pub async fn fs_category_counts(State(state): State<AppState>) -> Response {
    let extra_roots = state
        .inner
        .settings
        .read()
        .ok()
        .map(|s| s.local_media_roots.clone())
        .unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || device_category_counts_sync(&extra_roots))
        .await
        .unwrap_or_else(|_| {
            json!({
                "image": { "count": 0, "bytes": 0 },
                "video": { "count": 0, "bytes": 0 },
                "audio": { "count": 0, "bytes": 0 },
                "document": { "count": 0, "bytes": 0 },
                "scanned_files": 0,
                "truncated": false,
            })
        });
    Json(res).into_response()
}

// ---------------------------------------------------------------------------
// Axum handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct FsListQuery {
    pub path: String,
    pub sort: Option<String>,
    pub order: Option<String>,
    pub show_hidden: Option<bool>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/fs/list?path=...&sort=name&order=asc&show_hidden=false&cursor=...&limit=500`
pub async fn fs_list(State(state): State<AppState>, Query(q): Query<FsListQuery>) -> Response {
    let sort = q.sort.unwrap_or_else(|| "name".to_string());
    let order = q.order.unwrap_or_else(|| "asc".to_string());
    let show_hidden = q.show_hidden.unwrap_or(false);
    let cursor = q.cursor;
    let limit = q.limit.unwrap_or(DEFAULT_LIST_LIMIT);
    let path = q.path;
    if path.trim().to_ascii_lowercase().starts_with("nas://") {
        let config_home = match state.inner.dirs.read() {
            Ok(d) => d.config_home.clone(),
            Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
        };
        return match crate::cloud::list_nas_directory(
            &config_home,
            &path,
            &sort,
            &order,
            show_hidden,
            cursor.as_deref(),
            limit,
        )
        .await
        {
            Ok(v) => Json(v).into_response(),
            Err((st, msg)) => json_error(st, &msg),
        };
    }
    match tokio::task::spawn_blocking(move || {
        list_directory_sync(&path, &sort, &order, show_hidden, cursor.as_deref(), limit)
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsStatQuery {
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
}

/// `GET /api/fs/stat?path=...&recursive=false`
pub async fn fs_stat(State(state): State<AppState>, Query(q): Query<FsStatQuery>) -> Response {
    let path = q.path;
    let recursive = q.recursive;
    if path.trim().to_ascii_lowercase().starts_with("nas://") {
        let config_home = match state.inner.dirs.read() {
            Ok(d) => d.config_home.clone(),
            Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
        };
        return match crate::cloud::stat_nas_path(&config_home, &path, recursive).await {
            Ok(v) => Json(v).into_response(),
            Err((st, msg)) => json_error(st, &msg),
        };
    }
    match tokio::task::spawn_blocking(move || stat_path_sync(&path, recursive)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsMkdirReq {
    pub parent: String,
    pub name: String,
}

/// `POST /api/fs/mkdir`
pub async fn fs_mkdir(Json(req): Json<FsMkdirReq>) -> Response {
    match tokio::task::spawn_blocking(move || make_directory_sync(&req.parent, &req.name)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsRenameReq {
    pub path: String,
    pub new_name: String,
}

/// `POST /api/fs/rename`
pub async fn fs_rename(Json(req): Json<FsRenameReq>) -> Response {
    match tokio::task::spawn_blocking(move || rename_path_sync(&req.path, &req.new_name)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsCopyMoveReq {
    pub sources: Vec<String>,
    pub dest: String,
}

/// `POST /api/fs/copy`
pub async fn fs_copy(Json(req): Json<FsCopyMoveReq>) -> Response {
    match tokio::task::spawn_blocking(move || copy_paths_sync(&req.sources, &req.dest)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/move`
pub async fn fs_move(Json(req): Json<FsCopyMoveReq>) -> Response {
    match tokio::task::spawn_blocking(move || move_paths_sync(&req.sources, &req.dest)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsDeleteReq {
    pub paths: Vec<String>,
    #[serde(default = "default_true")]
    pub trash: bool,
}

fn default_true() -> bool {
    true
}

/// `POST /api/fs/delete`
pub async fn fs_delete(State(state): State<AppState>, Json(req): Json<FsDeleteReq>) -> Response {
    match tokio::task::spawn_blocking(move || delete_paths_sync(&state, &req.paths, req.trash)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `GET /api/fs/journal`
pub async fn fs_journal() -> Response {
    Json(journal_public()).into_response()
}

/// `GET /api/fs/trash`
pub async fn fs_trash_list(State(state): State<AppState>) -> Response {
    match tokio::task::spawn_blocking(move || list_trash_sync(&state)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsTrashRestoreReq {
    pub stored: String,
}

/// `POST /api/fs/trash/restore`
pub async fn fs_trash_restore(
    State(state): State<AppState>,
    Json(req): Json<FsTrashRestoreReq>,
) -> Response {
    match tokio::task::spawn_blocking(move || restore_trash_one_sync(&state, &req.stored)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/trash/delete` — permanently removes specific Trash items.
pub async fn fs_trash_delete(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    match tokio::task::spawn_blocking(move || delete_trash_items_sync(&state, &payload)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/trash/empty`
pub async fn fs_trash_empty(State(state): State<AppState>) -> Response {
    match tokio::task::spawn_blocking(move || empty_trash_sync(&state)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

fn list_trash_sync(state: &AppState) -> Result<Value, (StatusCode, String)> {
    let dir = trash_dir(state)?;
    let mut orig_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    {
        let guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        for op in guard.undo.iter().chain(guard.redo.iter()) {
            for ti in op.items.iter().chain(op.undo_trash.iter()) {
                orig_map.insert(ti.stored.clone(), ti.path.clone());
            }
        }
    }
    let mut items: Vec<Value> = Vec::new();
    let mut total_bytes: u64 = 0;
    if let Ok(rd) = fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let path = ent.path();
            let stored = path.to_string_lossy().to_string();
            let meta = ent.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            let size = if is_dir {
                folder_stats(&path, true).1
            } else {
                meta.as_ref().map(|m| m.len()).unwrap_or(0)
            };
            let modified_ms = meta
                .as_ref()
                .map(|m| ms_from_time(m.modified()))
                .unwrap_or(0);
            let raw_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let original_path = orig_map.get(&stored).cloned().unwrap_or_default();
            let display_name = if !original_path.is_empty() {
                Path::new(&original_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| raw_name.clone())
            } else if let Some((_, rest)) = raw_name.split_once("__") {
                rest.to_string()
            } else if let Some((prefix, rest)) = raw_name.split_once('_') {
                if prefix.bytes().all(|b| b.is_ascii_digit()) {
                    rest.to_string()
                } else {
                    raw_name.clone()
                }
            } else {
                raw_name.clone()
            };
            total_bytes = total_bytes.saturating_add(size);
            items.push(json!({
                "stored": stored,
                "name": display_name,
                "original_path": original_path,
                "size": size,
                "modified_ms": modified_ms,
                "is_dir": is_dir,
            }));
        }
    }
    items.sort_by(|a, b| {
        b["modified_ms"].as_u64().unwrap_or(0).cmp(&a["modified_ms"].as_u64().unwrap_or(0))
    });
    Ok(json!({ "items": items, "total_bytes": total_bytes }))
}

fn restore_trash_one_sync(state: &AppState, stored_raw: &str) -> Result<Value, (StatusCode, String)> {
    let dir = trash_dir(state)?;
    let stored = PathBuf::from(stored_raw);
    if fs::symlink_metadata(&stored).is_err() {
        return Err((StatusCode::NOT_FOUND, "Trash item not found".to_string()));
    }
    let canon_dir = fs::canonicalize(&dir).unwrap_or(dir);
    let stored_parent = stored
        .parent()
        .and_then(|p| fs::canonicalize(p).ok());
    if stored_parent.as_deref() != Some(canon_dir.as_path())
        || stored.file_name().is_none()
    {
        return Err((StatusCode::FORBIDDEN, "Invalid trash path".to_string()));
    }
    let mut orig_path: Option<String> = None;
    {
        let guard = journal().lock().unwrap_or_else(|e| e.into_inner());
        for op in guard.undo.iter().chain(guard.redo.iter()) {
            for ti in op.items.iter().chain(op.undo_trash.iter()) {
                if ti.stored == stored_raw {
                    orig_path = Some(ti.path.clone());
                    break;
                }
            }
            if orig_path.is_some() {
                break;
            }
        }
    }
    let target = if let Some(op) = orig_path {
        PathBuf::from(op)
    } else {
        let raw_name = stored
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let candidate_name = raw_name
            .split_once("__")
            .map(|(_, r)| r.to_string())
            .unwrap_or(raw_name);
        let clean_name = crate::config::safe_filename(&candidate_name)
            .unwrap_or_else(|_| "restored_item".to_string());
        let fallback_dir = home_dir().unwrap_or_else(|| PathBuf::from("/storage/emulated/0"));
        let mut dest = fallback_dir.join(&clean_name);
        if dest.exists() || fs::symlink_metadata(&dest).is_ok() {
            dest = fallback_dir.join(format!("restored_{clean_name}"));
            let mut idx = 2usize;
            while dest.exists() || fs::symlink_metadata(&dest).is_ok() {
                dest = fallback_dir.join(format!("restored_{idx}_{clean_name}"));
                idx += 1;
            }
        }
        dest
    };
    let ti = TrashItem {
        path: target.to_string_lossy().to_string(),
        stored: stored.to_string_lossy().to_string(),
    };
    restore_trash(&[ti])?;
    let restored_path = target.to_string_lossy().to_string();
    crate::media::notify_local_media_scanner(
        state,
        &[restored_path.clone(), stored_raw.to_string()],
    );
    Ok(json!({ "ok": true, "restored_to": restored_path }))
}

fn delete_trash_items_sync(state: &AppState, payload: &Value) -> Result<Value, (StatusCode, String)> {
    let dir = trash_dir(state)?;
    let canon_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
    let mut removed: u64 = 0;
    let items: Vec<String> = payload
        .get("stored")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut removed_paths: Vec<String> = Vec::new();
    for raw in items {
        let p = PathBuf::from(&raw);
        if p.file_name().is_none() {
            continue;
        }
        // Strictly restrict deletions to direct children of the app Trash directory.
        let Some(parent) = p.parent() else {
            continue;
        };
        let Ok(parent_canon) = fs::canonicalize(parent) else {
            continue;
        };
        if parent_canon != canon_dir || fs::symlink_metadata(&p).is_err() {
            continue;
        }
        if remove_any(&p).is_ok() {
            removed += 1;
            removed_paths.push(p.to_string_lossy().to_string());
        }
    }
    crate::media::notify_local_media_scanner(state, &removed_paths);
    Ok(json!({ "ok": true, "removed": removed }))
}

fn empty_trash_sync(state: &AppState) -> Result<Value, (StatusCode, String)> {
    let dir = trash_dir(state)?;
    let mut removed: u64 = 0;
    let mut removed_paths: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if remove_any(&p).is_ok() {
                removed += 1;
                removed_paths.push(p.to_string_lossy().to_string());
            }
        }
    }
    crate::media::notify_local_media_scanner(state, &removed_paths);
    Ok(json!({ "ok": true, "removed": removed }))
}

/// `POST /api/fs/undo`
pub async fn fs_undo(State(state): State<AppState>) -> Response {
    match tokio::task::spawn_blocking(move || undo_last_sync(&state)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/redo`
pub async fn fs_redo(State(state): State<AppState>) -> Response {
    match tokio::task::spawn_blocking(move || redo_last_sync(&state)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsRawQuery {
    pub path: String,
}

/// Serves bounded in-memory bytes (archive members) with the same HTTP `206` byte-range
/// contract as `media::serve_path_with_ranges`.
fn serve_bytes_with_ranges(data: Vec<u8>, media_type: &str, headers: &axum::http::HeaderMap) -> Response {
    let file_size = data.len() as u64;
    match crate::media::parse_byte_range(headers, file_size) {
        crate::media::RangeDecision::Unsatisfiable => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{file_size}"))],
            Json(json!({ "detail": "Requested range not satisfiable" })),
        )
            .into_response(),
        crate::media::RangeDecision::Partial { start, end } => {
            let slice = data
                .get(start as usize..=(end as usize).min(data.len().saturating_sub(1)))
                .unwrap_or(&[]);
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    (header::CONTENT_RANGE, format!("bytes {start}-{end}/{file_size}")),
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                    (header::CONTENT_LENGTH, slice.len().to_string()),
                    (header::CONTENT_TYPE, media_type.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                ],
                slice.to_vec(),
            )
                .into_response()
        }
        crate::media::RangeDecision::Full => (
            StatusCode::OK,
            [
                (header::ACCEPT_RANGES, "bytes".to_string()),
                (header::CONTENT_LENGTH, file_size.to_string()),
                (header::CONTENT_TYPE, media_type.to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            data,
        )
            .into_response(),
    }
}

/// `GET /api/fs/raw?path=...`: byte-range streaming for any local file (Quick Look).
pub async fn fs_raw(State(state): State<AppState>, Query(q): Query<FsRawQuery>, req: Request) -> Response {
    let headers = req.headers().clone();
    if q.path.trim().to_ascii_lowercase().starts_with("nas://") {
        let config_home = match state.inner.dirs.read() {
            Ok(d) => d.config_home.clone(),
            Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
        };
        return crate::cloud::nas_raw_response(&config_home, &q.path, &headers).await;
    }
    if q.path.contains("::") {
        let raw_path = q.path;
        return match tokio::task::spawn_blocking(move || {
            crate::fs_archives::read_archive_entry_bytes(
                &raw_path,
                crate::fs_archives::MAX_ARCHIVE_PREVIEW_BYTES,
            )
        })
        .await
        {
            Ok(Ok((data, mime))) => serve_bytes_with_ranges(data, &mime, &headers),
            Ok(Err((st, msg))) => json_error(st, &msg),
            Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
        };
    }
    let path = match validate_fs_path(&q.path) {
        Ok(p) => p,
        Err(st) => return json_error(st, "Invalid path"),
    };
    let meta = match fs::metadata(&path) {
        Ok(m) => m,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };
    if !meta.is_file() {
        return json_error(StatusCode::BAD_REQUEST, "Path is not a file");
    }
    let mime = mime_for(&path, false);
    crate::media::serve_path_with_ranges(&path, mime, &headers).await
}

#[derive(Debug, Deserialize)]
pub struct FsTextQuery {
    pub path: String,
    pub max_bytes: Option<usize>,
}

/// `GET /api/fs/text?path=...&max_bytes=...`: bounded UTF-8 text preview for Quick Look.
pub async fn fs_text(State(state): State<AppState>, Query(q): Query<FsTextQuery>) -> Response {
    let max_bytes = q.max_bytes.unwrap_or(MAX_TEXT_PREVIEW_BYTES).clamp(1024, 2_000_000);
    if q.path.trim().to_ascii_lowercase().starts_with("nas://") {
        let config_home = match state.inner.dirs.read() {
            Ok(d) => d.config_home.clone(),
            Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
        };
        return match crate::cloud::nas_text_preview(&config_home, &q.path, max_bytes).await {
            Ok(v) => Json(v).into_response(),
            Err((st, msg)) => json_error(st, &msg),
        };
    }
    if q.path.contains("::") {
        let raw_path = q.path;
        return match tokio::task::spawn_blocking(move || {
            crate::fs_archives::read_archive_text_preview(&raw_path, max_bytes)
        })
        .await
        {
            Ok(Ok(v)) => Json(v).into_response(),
            Ok(Err((st, msg))) => json_error(st, &msg),
            Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
        };
    }
    let path = match validate_fs_path(&q.path) {
        Ok(p) => p,
        Err(st) => return json_error(st, "Invalid path"),
    };
    match tokio::task::spawn_blocking(move || read_text_preview_sync(&path, max_bytes)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct FsThumbQuery {
    pub path: String,
    pub size: Option<usize>,
}

struct ThumbnailBytes {
    bytes: Vec<u8>,
    cache_hit: bool,
}

const THUMB_CACHE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const THUMB_CACHE_MAX_FILES: usize = 400;

fn prune_thumb_cache_lru(cache_dir: &Path, max_bytes: u64, max_files: usize) {
    let Ok(rd) = fs::read_dir(cache_dir) else {
        return;
    };
    let mut entries: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for item in rd.flatten() {
        let p = item.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jpg") {
            continue;
        }
        if let Ok(meta) = item.metadata() {
            if meta.is_file() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                total_bytes = total_bytes.saturating_add(len);
                entries.push((p, len, mtime));
            }
        }
    }
    if entries.len() <= max_files && total_bytes <= max_bytes {
        return;
    }
    // Evict oldest-modified thumbnails first until within both count and size budgets.
    entries.sort_by_key(|(_, _, t)| *t);
    let mut remaining_files = entries.len();
    for (p, len, _) in entries {
        if remaining_files <= max_files && total_bytes <= max_bytes {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            remaining_files = remaining_files.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(len);
        }
    }
}

fn thumb_cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FASTMOJO_THUMB_CACHE_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    std::env::temp_dir().join("FastMojoApp").join("fs_thumbnails")
}

fn thumb_cache_key(path: &Path, size: usize, file_size: u64, modified_ns: u128) -> String {
    let raw = format!(
        "v1|{}|{}|{}|{}",
        path.to_string_lossy().to_lowercase(),
        file_size,
        modified_ns,
        size
    );
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in raw.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn render_image_thumbnail(path: &Path, size: usize) -> Option<Vec<u8>> {
    let img = image::open(path).ok()?;
    let thumb = img.thumbnail(size as u32, size as u32).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    encoder.encode_image(&thumb).ok()?;
    if out.len() > 32 {
        Some(out)
    } else {
        None
    }
}

fn render_thumbnail_with_ffmpeg(
    ffmpeg: &Path,
    path: &Path,
    size: usize,
    seek: Option<f64>,
) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new(ffmpeg);
    if let Some(sec) = seek {
        cmd.args(["-ss", &format!("{sec:.3}")]);
    }
    cmd.args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={size}:{size}:force_original_aspect_ratio=decrease"),
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "pipe:1",
        ]);
    let out = crate::media::run_command_with_timeout(&mut cmd, THUMB_FFMPEG_TIMEOUT)?;
    if out.status.success() && out.stdout.len() > 32 {
        Some(out.stdout)
    } else {
        None
    }
}

fn build_thumbnail_sync(raw_path: &str, size: usize) -> Result<ThumbnailBytes, (StatusCode, String)> {
    let path = validate_fs_path(raw_path).map_err(|st| (st, "Invalid path".to_string()))?;
    let meta = fs::metadata(&path).map_err(|_| (StatusCode::NOT_FOUND, "File not found".to_string()))?;
    if !meta.is_file() {
        return Err((StatusCode::BAD_REQUEST, "Thumbnails are only available for files".to_string()));
    }
    let size = size.clamp(THUMB_MIN_SIZE, THUMB_MAX_SIZE);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let is_image = IMAGE_EXTENSIONS.contains(&ext.as_str())
        || matches!(ext.as_str(), "heic" | "avif" | "raw");
    let is_video = VIDEO_EXTENSIONS.contains(&ext.as_str());
    if !is_image && !is_video {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "No thumbnail available for this file type".to_string()));
    }
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = thumb_cache_key(&path, size, meta.len(), modified_ns);
    let cache_dir = thumb_cache_dir();
    let _ = fs::create_dir_all(&cache_dir);
    let cache_path = cache_dir.join(format!("{key}.jpg"));
    if let Ok(data) = fs::read(&cache_path) {
        if data.len() > 32 {
            return Ok(ThumbnailBytes { bytes: data, cache_hit: true });
        }
    }
    let mut bytes = if is_image {
        render_image_thumbnail(&path, size)
    } else {
        None
    };
    if bytes.is_none() {
        let ffmpeg = crate::media::resolve_media_tool(None, "ffmpeg").ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Thumbnails require ffmpeg for this file".to_string(),
            )
        })?;
        if is_video && meta.len() > 64 * 1024 {
            bytes = render_thumbnail_with_ffmpeg(&ffmpeg, &path, size, Some(0.5));
        }
        if bytes.is_none() {
            bytes = render_thumbnail_with_ffmpeg(&ffmpeg, &path, size, None);
        }
    }
    let bytes = bytes.ok_or_else(|| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Could not generate thumbnail for this file".to_string(),
        )
    })?;
    let tmp = cache_dir.join(format!("{key}.{}.tmp", std::process::id()));
    if fs::write(&tmp, &bytes).is_ok() {
        let _ = fs::remove_file(&cache_path);
        let _ = fs::rename(&tmp, &cache_path);
        let _ = fs::remove_file(&tmp);
        prune_thumb_cache_lru(&cache_dir, THUMB_CACHE_MAX_BYTES, THUMB_CACHE_MAX_FILES);
    }
    Ok(ThumbnailBytes { bytes, cache_hit: false })
}

/// `GET /api/fs/thumbnail?path=...&size=256`: disk-cached JPEG thumbnails for grids and photos.
pub async fn fs_thumbnail(Query(q): Query<FsThumbQuery>) -> Response {
    let size = q.size.unwrap_or(THUMB_DEFAULT_SIZE);
    match tokio::task::spawn_blocking(move || build_thumbnail_sync(&q.path, size)).await {
        Ok(Ok(thumb)) => {
            let mut resp = Response::new(Body::from(thumb.bytes));
            *resp.status_mut() = StatusCode::OK;
            let headers = resp.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            headers.insert(
                header::HeaderName::from_static("x-thumb-cache"),
                HeaderValue::from_static(if thumb.cache_hit { "hit" } else { "miss" }),
            );
            resp
        }
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

fn read_text_preview_sync(path: &Path, max_bytes: usize) -> Result<Value, (StatusCode, String)> {
    let meta = fs::metadata(path).map_err(|_| (StatusCode::NOT_FOUND, "File not found".to_string()))?;
    if !meta.is_file() {
        return Err((StatusCode::BAD_REQUEST, "Path is not a file".to_string()));
    }
    let size = meta.len();
    let mut file = fs::File::open(path).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read file: {e}")))?;
    let mut buf = vec![0u8; max_bytes];
    let mut read_total = 0usize;
    loop {
        match file.read(&mut buf[read_total..]) {
            Ok(0) => break,
            Ok(n) => {
                read_total += n;
                if read_total >= max_bytes {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buf.truncate(read_total);
    let binary = buf.iter().take(4096).any(|b| *b == 0);
    let content = if binary {
        String::new()
    } else {
        let s = String::from_utf8_lossy(&buf);
        s.trim_start_matches('\u{feff}').to_string()
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mime = mime_for(path, false);
    Ok(json!({
        "path": path.to_string_lossy().to_string(),
        "name": name,
        "size": size,
        "truncated": size > read_total as u64,
        "binary": binary,
        "content": content,
        "mime": mime,
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn test_journal_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    let guard = TEST_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reset_journal();
    guard
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        test_journal_lock()
    }

    fn test_state(root: &Path) -> AppState {
        AppState::new(root.to_path_buf(), None, None).expect("state")
    }

    #[test]
    fn validates_paths_and_names() {
        let _g = lock();
        assert!(validate_fs_path("").is_err());
        assert!(validate_fs_path("relative/path").is_err());
        assert!(validate_fs_path("bad\0path").is_err());
        #[cfg(windows)]
        {
            assert!(validate_fs_path("C:\\temp\\..\\windows").is_err());
            assert!(validate_fs_path("C:\\temp").is_ok());
            assert!(validate_entry_name("CON").is_err());
            assert!(validate_entry_name("bad:name").is_err());
        }
        #[cfg(not(windows))]
        {
            assert!(validate_fs_path("/tmp/../etc").is_err());
            assert!(validate_fs_path("/tmp").is_ok());
        }
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("good name.txt").is_ok());
    }

    #[test]
    fn list_sort_paginate_and_hide() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("b.txt"), b"hello").unwrap();
        fs::write(root.join("a.md"), b"# a").unwrap();
        fs::write(root.join(".hidden"), b"x").unwrap();
        fs::create_dir(root.join("Folder")).unwrap();

        let v = list_directory_sync(root.to_str().unwrap(), "name", "asc", false, None, 500).unwrap();
        assert_eq!(v["total"], 3);
        let names: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names[0], "Folder");
        assert_eq!(names[1], "a.md");
        assert_eq!(names[2], "b.txt");
        assert_eq!(v["entries"][0]["child_count"], 0);
        assert_eq!(v["entries"][1]["child_count"], 0);

        let hidden = list_directory_sync(root.to_str().unwrap(), "name", "asc", true, None, 500).unwrap();
        assert_eq!(hidden["total"], 4);

        let page1 = list_directory_sync(root.to_str().unwrap(), "name", "asc", false, None, 2).unwrap();
        assert_eq!(page1["entries"].as_array().unwrap().len(), 2);
        let cursor = page1["next_cursor"].as_str().unwrap().to_string();
        let page2 = list_directory_sync(root.to_str().unwrap(), "name", "asc", false, Some(&cursor), 2).unwrap();
        assert_eq!(page2["entries"].as_array().unwrap().len(), 1);
        assert!(page2["next_cursor"].is_null());

        let desc = list_directory_sync(root.to_str().unwrap(), "name", "desc", false, None, 500).unwrap();
        let dnames: Vec<&str> = desc["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(dnames[0], "Folder");
        assert_eq!(dnames[1], "b.txt");

        assert!(list_directory_sync("relative", "name", "asc", false, None, 10).is_err());
        assert!(list_directory_sync(root.join("missing").to_str().unwrap(), "name", "asc", false, None, 10).is_err());
    }

    #[test]
    fn stat_reports_children_and_recursive_size() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub").join("f.bin"), vec![0u8; 10]).unwrap();
        let v = stat_path_sync(root.to_str().unwrap(), true).unwrap();
        assert_eq!(v["child_count"], 1);
        assert_eq!(v["size"], 10);
        assert_eq!(v["recursive_size"], true);
        let file = stat_path_sync(root.join("sub").join("f.bin").to_str().unwrap(), false).unwrap();
        assert_eq!(file["size"], 10);
        assert_eq!(file["is_dir"], false);

        let listed = list_directory_sync(root.to_str().unwrap(), "name", "asc", false, None, 500).unwrap();
        let entries = listed["entries"].as_array().unwrap();
        let sub = entries.iter().find(|e| e["name"] == "sub").unwrap();
        assert_eq!(sub["child_count"], 1);
    }

    #[test]
    fn mkdir_rename_copy_move_delete_with_undo_redo() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = test_state(&dir.path().join("_cfg"));
        fs::write(root.join("alpha.txt"), b"alpha").unwrap();
        fs::write(root.join("beta.txt"), b"beta").unwrap();
        fs::write(root.join("move_me.txt"), b"move me").unwrap();
        fs::create_dir(root.join("FolderA")).unwrap();
        fs::write(root.join("FolderA").join("inside.txt"), b"inside").unwrap();
        fs::create_dir(root.join("dest")).unwrap();
        let r = |p: &str| root.join(p).to_string_lossy().to_string();

        // mkdir + collision
        assert!(make_directory_sync(&r(""), "NewDir").is_ok());
        assert!(root.join("NewDir").is_dir());
        assert!(make_directory_sync(&r(""), "NewDir").is_err());
        assert!(make_directory_sync(&r(""), "bad/name").is_err());

        // rename + collision
        assert!(rename_path_sync(&r("alpha.txt"), "renamed.txt").is_ok());
        assert!(!root.join("alpha.txt").exists());
        assert_eq!(fs::read(root.join("renamed.txt")).unwrap(), b"alpha");
        assert!(rename_path_sync(&r("renamed.txt"), "beta.txt").is_err());
        assert!(root.join("renamed.txt").exists());

        // copy file + folder, reject collision
        assert!(copy_paths_sync(&[r("renamed.txt"), r("FolderA")], &r("dest")).is_ok());
        assert_eq!(fs::read(root.join("dest").join("renamed.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(root.join("dest").join("FolderA").join("inside.txt")).unwrap(), b"inside");
        assert!(copy_paths_sync(&[r("beta.txt")], &r("dest")).is_ok());
        assert!(copy_paths_sync(&[r("beta.txt")], &r("dest")).is_err());
        assert!(copy_paths_sync(&[r("FolderA")], &r("FolderA")).is_err());

        // move + collision
        assert!(move_paths_sync(&[r("move_me.txt")], &r("dest")).is_ok());
        assert!(!root.join("move_me.txt").exists());
        assert_eq!(fs::read(root.join("dest").join("move_me.txt")).unwrap(), b"move me");
        assert!(move_paths_sync(&[r("beta.txt")], &r("dest")).is_err());
        assert!(root.join("beta.txt").exists());

        // undo move, copy, copy, rename, mkdir
        assert!(undo_last_sync(&state).is_ok()); // move
        assert!(root.join("move_me.txt").exists());
        assert!(!root.join("dest").join("move_me.txt").exists());
        assert!(undo_last_sync(&state).is_ok()); // copy beta
        assert!(!root.join("dest").join("beta.txt").exists());
        assert!(undo_last_sync(&state).is_ok()); // copy renamed+FolderA
        assert!(!root.join("dest").join("renamed.txt").exists());
        assert!(undo_last_sync(&state).is_ok()); // rename
        assert!(root.join("alpha.txt").exists());
        assert!(undo_last_sync(&state).is_ok()); // mkdir
        assert!(!root.join("NewDir").exists());
        assert!(undo_last_sync(&state).is_err());

        // redo all five
        for _ in 0..5 {
            assert!(redo_last_sync(&state).is_ok());
        }
        assert!(root.join("NewDir").is_dir());
        assert!(root.join("dest").join("renamed.txt").exists());
        assert!(root.join("dest").join("beta.txt").exists());
        assert!(root.join("dest").join("move_me.txt").exists());
        assert!(!root.join("move_me.txt").exists());
        assert!(redo_last_sync(&state).is_err());

        // trash + undo + redo + undo
        assert!(delete_paths_sync(&state, &[r("beta.txt")], true).is_ok());
        assert!(!root.join("beta.txt").exists());
        assert!(undo_last_sync(&state).is_ok());
        assert_eq!(fs::read(root.join("beta.txt")).unwrap(), b"beta");
        assert!(redo_last_sync(&state).is_ok());
        assert!(!root.join("beta.txt").exists());
        assert!(undo_last_sync(&state).is_ok());
        assert_eq!(fs::read(root.join("beta.txt")).unwrap(), b"beta");

        // permanent delete is not undoable
        reset_journal();
        assert!(delete_paths_sync(&state, &[r("dest/move_me.txt")], false).is_ok());
        assert!(!root.join("dest").join("move_me.txt").exists());
        assert!(undo_last_sync(&state).is_err());
    }

    #[test]
    fn text_preview_is_bounded_and_detects_binary() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("note.md"), "# Title").unwrap();
        let v = read_text_preview_sync(&root.join("note.md"), 4096).unwrap();
        assert_eq!(v["content"], "# Title");
        assert_eq!(v["binary"], false);
        fs::write(root.join("bin.dat"), [0u8, 1, 2]).unwrap();
        let b = read_text_preview_sync(&root.join("bin.dat"), 4096).unwrap();
        assert_eq!(b["binary"], true);
        assert_eq!(b["content"], "");
        fs::write(root.join("big.txt"), vec![b'a'; 5000]).unwrap();
        let t = read_text_preview_sync(&root.join("big.txt"), 2048).unwrap();
        assert_eq!(t["truncated"], true);
        assert_eq!(t["content"].as_str().unwrap().len(), 2048);
    }

    #[test]
    fn thumbnail_cache_validation_and_errors() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cache = root.join("thumb_cache");
        std::env::set_var("FASTMOJO_THUMB_CACHE_DIR", &cache);
        let img_path = root.join("sample.png");
        let img = image::RgbImage::from_pixel(320, 160, image::Rgb([200, 40, 40]));
        img.save(&img_path).unwrap();

        let first = build_thumbnail_sync(img_path.to_str().unwrap(), 128).unwrap();
        assert!(!first.cache_hit);
        assert!(first.bytes.starts_with(&[0xff, 0xd8]));
        let decoded = image::load_from_memory(&first.bytes).unwrap();
        assert!(decoded.width() <= 128 && decoded.height() <= 128);

        let second = build_thumbnail_sync(img_path.to_str().unwrap(), 128).unwrap();
        assert!(second.cache_hit);
        assert_eq!(first.bytes, second.bytes);

        let tiny = build_thumbnail_sync(img_path.to_str().unwrap(), 1).unwrap();
        let decoded_tiny = image::load_from_memory(&tiny.bytes).unwrap();
        assert!(decoded_tiny.width() <= 48 && decoded_tiny.height() <= 48);

        let txt = root.join("note.txt");
        fs::write(&txt, b"hello").unwrap();
        assert_eq!(
            build_thumbnail_sync(txt.to_str().unwrap(), 128).err().unwrap().0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            build_thumbnail_sync(root.to_str().unwrap(), 128).err().unwrap().0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            build_thumbnail_sync(root.join("missing.png").to_str().unwrap(), 128).err().unwrap().0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            build_thumbnail_sync("relative/sample.png", 128).err().unwrap().0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            build_thumbnail_sync("bad\0path.png", 128).err().unwrap().0,
            StatusCode::BAD_REQUEST
        );

        std::env::remove_var("FASTMOJO_THUMB_CACHE_DIR");
    }
}
