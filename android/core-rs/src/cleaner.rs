//! Cleaner (Space Analyzer): folder sizes, largest files, junk summary and duplicate finder.
//!
//! Cross-platform parity with Python `backend/services/cleaner.py`. Every scanner is read-only
//! and bounded; deletion uses the existing `/api/fs/delete` Trash flow.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::fs_manager::{entry_kind, json_error, validate_fs_path};

const MAX_SCAN_ENTRIES: usize = 80_000;
const MAX_DUPLICATE_FILES: usize = 40_000;
const MAX_SCAN_DEPTH: usize = 16;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 500;
const MAX_EMPTY_FOLDERS: usize = 200;
const MAX_DUPLICATE_GROUPS: usize = 200;
const DEFAULT_DUPLICATES_MIN_SIZE: u64 = 1024 * 1024;
const HASH_CHUNK: u64 = 64 * 1024;
const HASH_FULL_THRESHOLD: u64 = HASH_CHUNK * 2;

const SKIP_DIR_NAMES: &[&str] = &["$RECYCLE.BIN", "System Volume Information"];
const APK_EXTS: &[&str] = &["apk", "apks", "xapk"];
const INSTALLER_EXTS: &[&str] = &["exe", "msi", "msp", "dmg", "pkg", "deb", "rpm"];
const ARCHIVE_EXTS: &[&str] = &["zip", "7z", "rar", "tar", "gz", "bz2", "xz", "tgz", "iso"];
const TEMP_EXTS: &[&str] = &["tmp", "temp", "log", "bak", "old", "dmp", "cache", "part"];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v", "ts", "mts", "m2ts", "3gp",
];

fn validate_cleaner_dir(raw_path: &str) -> Result<PathBuf, (StatusCode, String)> {
    let low = raw_path.trim().to_ascii_lowercase();
    if low.starts_with("nas://") || raw_path.contains("::") {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cleaner only supports local folders".to_string(),
        ));
    }
    let path = validate_fs_path(raw_path).map_err(|s| (s, "Invalid path".to_string()))?;
    let meta = fs::metadata(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (StatusCode::NOT_FOUND, "Folder not found".to_string())
        } else if e.kind() == std::io::ErrorKind::PermissionDenied {
            (StatusCode::FORBIDDEN, "Permission denied".to_string())
        } else {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Cannot read folder: {e}"),
            )
        }
    })?;
    if !meta.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Path is not a directory".to_string(),
        ));
    }
    Ok(path)
}

fn map_read_dir_error(e: std::io::Error) -> (StatusCode, String) {
    if e.kind() == std::io::ErrorKind::NotFound {
        (StatusCode::NOT_FOUND, "Folder not found".to_string())
    } else if e.kind() == std::io::ErrorKind::PermissionDenied {
        (StatusCode::FORBIDDEN, "Permission denied".to_string())
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("Cannot read folder: {e}"),
        )
    }
}

fn is_hidden_entry(name: &str, meta: Option<&fs::Metadata>) -> bool {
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

fn should_skip_dir(path: &Path, name: &str) -> bool {
    if SKIP_DIR_NAMES.contains(&name) {
        return true;
    }
    if !cfg!(windows) {
        let s = path.to_string_lossy();
        if matches!(s.as_ref(), "/proc" | "/sys" | "/dev" | "/run") {
            return true;
        }
    }
    false
}

fn modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn junk_category(name: &str, ext: &str) -> Option<&'static str> {
    if APK_EXTS.contains(&ext) {
        return Some("apk");
    }
    if INSTALLER_EXTS.contains(&ext) {
        return Some("installers");
    }
    if ARCHIVE_EXTS.contains(&ext) {
        return Some("archives");
    }
    if TEMP_EXTS.contains(&ext) {
        return Some("temp");
    }
    if VIDEO_EXTS.contains(&ext) {
        let low = name.to_ascii_lowercase();
        if low.contains("screenrecord")
            || low.contains("screen_record")
            || low.contains("screen recording")
            || low.contains("screen-recording")
        {
            return Some("screen_recordings");
        }
    }
    None
}

#[derive(Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct ScanFile {
    size: u64,
    path: String,
    name: String,
    ext: String,
    kind: String,
    modified_ms: u64,
}

#[derive(Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct JunkFile {
    size: u64,
    path: String,
    name: String,
    ext: String,
    modified_ms: u64,
    category: String,
}

#[derive(Clone, Default)]
struct JunkCounter {
    count: usize,
    bytes: u64,
}

struct ScanAccum {
    top_heap: BinaryHeap<Reverse<ScanFile>>,
    junk_heap: BinaryHeap<Reverse<JunkFile>>,
    junk: HashMap<&'static str, JunkCounter>,
    limit: usize,
    total_bytes: u64,
    file_count: usize,
    dir_count: usize,
    scanned_entries: usize,
    truncated: bool,
    empty_folders: Vec<String>,
    empty_total: usize,
}

impl ScanAccum {
    fn new(limit: usize) -> Self {
        let mut junk = HashMap::new();
        for key in ["apk", "installers", "archives", "temp", "screen_recordings"] {
            junk.insert(key, JunkCounter::default());
        }
        Self {
            top_heap: BinaryHeap::new(),
            junk_heap: BinaryHeap::new(),
            junk,
            limit,
            total_bytes: 0,
            file_count: 0,
            dir_count: 0,
            scanned_entries: 0,
            truncated: false,
            empty_folders: Vec::new(),
            empty_total: 0,
        }
    }

    fn push_top(&mut self, item: ScanFile) {
        if self.top_heap.len() < self.limit {
            self.top_heap.push(Reverse(item));
        } else if let Some(root) = self.top_heap.peek() {
            if item > root.0 {
                self.top_heap.pop();
                self.top_heap.push(Reverse(item));
            }
        }
    }

    fn push_junk(&mut self, item: JunkFile) {
        if self.junk_heap.len() < self.limit {
            self.junk_heap.push(Reverse(item));
        } else if let Some(root) = self.junk_heap.peek() {
            if item > root.0 {
                self.junk_heap.pop();
                self.junk_heap.push(Reverse(item));
            }
        }
    }

    fn add_file(&mut self, path: &Path, name: &str, meta: &fs::Metadata, folder: Option<&mut (u64, usize)>) {
        self.file_count += 1;
        let size = meta.len();
        self.total_bytes = self.total_bytes.saturating_add(size);
        if let Some(f) = folder {
            f.0 = f.0.saturating_add(size);
            f.1 += 1;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let modified = modified_ms(meta);
        let kind = entry_kind(name, false).to_string();
        let path_str = path.to_string_lossy().to_string();
        self.push_top(ScanFile {
            size,
            path: path_str.clone(),
            name: name.to_string(),
            ext: ext.clone(),
            kind,
            modified_ms: modified,
        });
        if let Some(cat) = junk_category(name, &ext) {
            if let Some(counter) = self.junk.get_mut(cat) {
                counter.count += 1;
                counter.bytes = counter.bytes.saturating_add(size);
            }
            self.push_junk(JunkFile {
                size,
                path: path_str,
                name: name.to_string(),
                ext,
                modified_ms: modified,
                category: cat.to_string(),
            });
        }
    }
}

fn scan_space_sync(
    raw_path: &str,
    limit: usize,
    include_hidden: bool,
) -> Result<Value, (StatusCode, String)> {
    let root = validate_cleaner_dir(raw_path)?;
    let started = Instant::now();
    let limit = limit.clamp(1, MAX_LIMIT);

    let rd = fs::read_dir(&root).map_err(map_read_dir_error)?;
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    let mut acc = ScanAccum::new(limit);
    let mut folders: Vec<Value> = Vec::new();

    for child in children {
        if acc.scanned_entries >= MAX_SCAN_ENTRIES {
            acc.truncated = true;
            break;
        }
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if !include_hidden && is_hidden_entry(&name, Some(&meta)) {
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir(&child, &name) {
                continue;
            }
            acc.scanned_entries += 1;
            acc.dir_count += 1;
            let mut folder_stats = (0u64, 0usize); // bytes, file_count
            let mut folder_dirs: usize = 1;
            let mut stack: Vec<(PathBuf, usize)> = vec![(child.clone(), 1)];
            while let Some((current, depth)) = stack.pop() {
                if acc.truncated {
                    break;
                }
                let Ok(rd) = fs::read_dir(&current) else {
                    continue;
                };
                let mut saw_any = false;
                for entry in rd.flatten() {
                    saw_any = true;
                    if acc.scanned_entries >= MAX_SCAN_ENTRIES {
                        acc.truncated = true;
                        break;
                    }
                    acc.scanned_entries += 1;
                    let p = entry.path();
                    let ename = entry.file_name().to_string_lossy().to_string();
                    let Ok(emeta) = fs::symlink_metadata(&p) else {
                        continue;
                    };
                    if emeta.file_type().is_symlink() {
                        continue;
                    }
                    if !include_hidden && is_hidden_entry(&ename, Some(&emeta)) {
                        continue;
                    }
                    if emeta.is_dir() {
                        if should_skip_dir(&p, &ename) {
                            continue;
                        }
                        acc.dir_count += 1;
                        folder_dirs += 1;
                        if depth < MAX_SCAN_DEPTH {
                            stack.push((p, depth + 1));
                        }
                    } else if emeta.is_file() {
                        acc.add_file(&p, &ename, &emeta, Some(&mut folder_stats));
                    }
                }
                if !saw_any {
                    acc.empty_total += 1;
                    if acc.empty_folders.len() < MAX_EMPTY_FOLDERS {
                        acc.empty_folders.push(current.to_string_lossy().to_string());
                    }
                }
            }
            folders.push(json!({
                "name": name,
                "path": child.to_string_lossy().to_string(),
                "size": folder_stats.0,
                "file_count": folder_stats.1,
                "dir_count": folder_dirs,
            }));
        } else if meta.is_file() {
            acc.scanned_entries += 1;
            acc.add_file(&child, &name, &meta, None);
        }
    }

    folders.sort_by(|a, b| {
        let sa = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        let sb = b.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        sb.cmp(&sa)
            .then_with(|| {
                let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
                let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
                na.cmp(&nb)
            })
            .then_with(|| {
                let pa = a.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let pb = b.get("path").and_then(|v| v.as_str()).unwrap_or("");
                pa.cmp(pb)
            })
    });

    let mut top_files: Vec<ScanFile> = acc.top_heap.into_iter().map(|r| r.0).collect();
    top_files.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut junk_files: Vec<JunkFile> = acc.junk_heap.into_iter().map(|r| r.0).collect();
    junk_files.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.path.cmp(&b.path))
    });

    let junk_val = |key: &str| -> Value {
        let c = acc.junk.get(key).cloned().unwrap_or_default();
        json!({ "count": c.count, "bytes": c.bytes })
    };

    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root.to_string_lossy().to_string());

    Ok(json!({
        "path": root.to_string_lossy().to_string(),
        "name": root_name,
        "total_bytes": acc.total_bytes,
        "file_count": acc.file_count,
        "dir_count": acc.dir_count,
        "scanned_entries": acc.scanned_entries,
        "truncated": acc.truncated,
        "scan_ms": started.elapsed().as_millis() as u64,
        "top_folders": folders,
        "top_files": top_files,
        "junk": {
            "apk": junk_val("apk"),
            "installers": junk_val("installers"),
            "archives": junk_val("archives"),
            "temp": junk_val("temp"),
            "screen_recordings": junk_val("screen_recordings"),
        },
        "junk_files": junk_files,
        "empty_folders": acc.empty_folders.clone(),
        "empty_folders_total": acc.empty_total,
    }))
}

fn partial_hash(path: &Path, size: u64) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    if size <= HASH_FULL_THRESHOLD {
        let mut data = Vec::new();
        file.read_to_end(&mut data).ok()?;
        hasher.update(&data);
    } else {
        let mut buf = vec![0u8; HASH_CHUNK as usize];
        let n = file.read(&mut buf).ok()?;
        hasher.update(&buf[..n]);
        file.seek(SeekFrom::End(-(HASH_CHUNK as i64))).ok()?;
        let n2 = file.read(&mut buf).ok()?;
        hasher.update(&buf[..n2]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{:02x}", byte));
    }
    Some(hex)
}

#[derive(Clone)]
struct DupItem {
    path: String,
    name: String,
    ext: String,
    modified_ms: u64,
}

fn find_duplicates_sync(
    raw_path: &str,
    min_size: u64,
    include_hidden: bool,
) -> Result<Value, (StatusCode, String)> {
    let root = validate_cleaner_dir(raw_path)?;
    let started = Instant::now();
    let min_size = min_size.max(1);

    let mut files_by_size: HashMap<u64, Vec<DupItem>> = HashMap::new();
    let mut scanned_files: usize = 0;
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
    while let Some((current, depth)) = stack.pop() {
        if truncated {
            break;
        }
        let Ok(rd) = fs::read_dir(&current) else {
            continue;
        };
        for entry in rd.flatten() {
            if scanned_files >= MAX_DUPLICATE_FILES {
                truncated = true;
                break;
            }
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if !include_hidden && is_hidden_entry(&name, Some(&meta)) {
                continue;
            }
            if meta.is_dir() {
                if should_skip_dir(&p, &name) {
                    continue;
                }
                if depth < MAX_SCAN_DEPTH {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            scanned_files += 1;
            let size = meta.len();
            if size < min_size || size == 0 {
                continue;
            }
            let ext = ext_of(&p);
            files_by_size.entry(size).or_default().push(DupItem {
                path: p.to_string_lossy().to_string(),
                name,
                ext,
                modified_ms: modified_ms(&meta),
            });
        }
    }

    let mut candidate_files: usize = 0;
    let mut grouped: HashMap<(u64, String), Vec<DupItem>> = HashMap::new();
    for (size, items) in files_by_size.into_iter() {
        if items.len() < 2 {
            continue;
        }
        candidate_files += items.len();
        for item in items {
            let Some(digest) = partial_hash(Path::new(&item.path), size) else {
                continue;
            };
            grouped.entry((size, digest)).or_default().push(item);
        }
    }

    let mut groups: Vec<(u64, u64, String, Vec<DupItem>)> = Vec::new();
    let mut total_wasted: u64 = 0;
    for ((size, digest), mut items) in grouped.into_iter() {
        if items.len() < 2 {
            continue;
        }
        items.sort_by(|a, b| a.path.cmp(&b.path));
        let wasted = size.saturating_mul((items.len() - 1) as u64);
        total_wasted = total_wasted.saturating_add(wasted);
        groups.push((wasted, size, digest, items));
    }
    groups.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let total_groups = groups.len();
    let groups_json: Vec<Value> = groups
        .into_iter()
        .take(MAX_DUPLICATE_GROUPS)
        .map(|(wasted, size, digest, items)| {
            let item_vals: Vec<Value> = items
                .into_iter()
                .map(|it| {
                    json!({
                        "name": it.name,
                        "path": it.path,
                        "size": size,
                        "ext": it.ext,
                        "modified_ms": it.modified_ms,
                    })
                })
                .collect();
            json!({
                "size": size,
                "hash": digest,
                "wasted_bytes": wasted,
                "count": item_vals.len(),
                "items": item_vals,
            })
        })
        .collect();

    Ok(json!({
        "path": root.to_string_lossy().to_string(),
        "min_size": min_size,
        "scanned_files": scanned_files,
        "candidate_files": candidate_files,
        "truncated": truncated,
        "scan_ms": started.elapsed().as_millis() as u64,
        "groups": groups_json,
        "total_groups": total_groups,
        "total_wasted_bytes": total_wasted,
    }))
}

#[derive(Debug, Deserialize)]
pub struct CleanerScanQuery {
    pub path: String,
    pub limit: Option<usize>,
    pub include_hidden: Option<bool>,
}

/// `GET /api/cleaner/scan?path=...&limit=50&include_hidden=false`
pub async fn cleaner_scan(Query(q): Query<CleanerScanQuery>) -> Response {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
    let include_hidden = q.include_hidden.unwrap_or(false);
    let path = q.path;
    match tokio::task::spawn_blocking(move || scan_space_sync(&path, limit, include_hidden)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cleaner worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct CleanerDupQuery {
    pub path: String,
    pub min_size: Option<u64>,
    pub include_hidden: Option<bool>,
}

/// `GET /api/cleaner/duplicates?path=...&min_size=1048576&include_hidden=false`
pub async fn cleaner_duplicates(Query(q): Query<CleanerDupQuery>) -> Response {
    let min_size = q.min_size.unwrap_or(DEFAULT_DUPLICATES_MIN_SIZE);
    let include_hidden = q.include_hidden.unwrap_or(false);
    let path = q.path;
    match tokio::task::spawn_blocking(move || {
        find_duplicates_sync(&path, min_size, include_hidden)
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cleaner worker failed"),
    }
}
