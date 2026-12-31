//! Cleaner (Space Analyzer): folder sizes, largest files, junk summary and duplicate finder.
//!
//! Cross-platform parity with Python `backend/services/cleaner.py`. Every scanner is read-only
//! and bounded; deletion uses the existing `/api/fs/delete` Trash flow.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use axum::extract::{Query, State};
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

// ---------------------------------------------------------------------------
// Phase 2: Windows safe leftover scan and trash-only cleanup
// ---------------------------------------------------------------------------

const MAX_LEFTOVER_ENTRIES: usize = 300;
const MAX_ORPHAN_ENTRIES: usize = 100;
const MAX_REGISTRY_ENTRIES: usize = 4000;
const MAX_WALK_DEPTH: usize = 12;
const MAX_WALK_ENTRIES_PER_FOLDER: usize = 8000;
const MAX_WALK_ENTRIES_TOTAL: usize = 80_000;
const MAX_DELETE_PATHS: usize = 300;
const SCAN_BUDGET: Duration = Duration::from_secs(20);

const GENERIC_TOKENS: &[&str] = &[
    "the", "and", "for", "of", "inc", "llc", "ltd", "corp", "corporation", "company", "limited",
    "gmbh", "co", "app", "apps", "application", "applications", "software", "studio", "studios",
    "technology", "technologies", "solution", "solutions", "system", "systems", "service",
    "services", "client", "desktop", "windows", "win", "microsoft", "version", "update",
    "updater", "setup", "installer", "runtime", "framework", "redistributable", "x64", "x86",
    "edition", "pro", "premium", "enterprise", "home", "free", "trial", "beta", "alpha",
    "stable",
];

const PROTECTED_NAMES: &[&str] = &[
    "microsoft", "packages", "programs", "temp", "tmp", "windows", "programdata",
    "application data", "local settings", "connecteddevicesplatform", "comms", "crashdumps",
    "pcsettings", "history", "iconcache", "package cache", "npm-cache", "pip", "uv", "yarn",
    "nuget", "node-gyp", "electron", "d3dscache", "common files", "internet explorer",
    "windows defender", "system volume information", "$recycle.bin", "appdata", "local",
    "roaming", "users", "desktop", "documents", "downloads", "public", "default", "all users",
    "start menu", "sendto", "templates", "cookies", "netcache", "webcache", "wmi",
    "regidlebackup", "spp", "usoshared", "usoprivate",
];

#[derive(Clone, Debug, Default)]
struct UninstallEntry {
    name: String,
    publisher: String,
    version: String,
    install_location: String,
    uninstall_string: String,
    quiet_uninstall_string: String,
    registry_path: String,
}

#[cfg(target_os = "windows")]
mod win_uninstall {
    use super::UninstallEntry;
    use std::ptr;

    type Hkey = *mut core::ffi::c_void;
    type Long = i32;
    const HKEY_LOCAL_MACHINE: Hkey = 0x8000_0002usize as Hkey;
    const HKEY_CURRENT_USER: Hkey = 0x8000_0001usize as Hkey;
    const KEY_READ: u32 = 0x0002_0019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;
    const ERROR_SUCCESS: Long = 0;
    const ERROR_MORE_DATA: Long = 234;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            subkey: *const u16,
            options: u32,
            sam: u32,
            result: *mut Hkey,
        ) -> Long;
        fn RegEnumKeyExW(
            hkey: Hkey,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut u64,
        ) -> Long;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *mut u32,
            reg_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> Long;
        fn RegCloseKey(hkey: Hkey) -> Long;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn from_wide_units(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn query_string(key: Hkey, value: &str) -> String {
        let name = wide(value);
        let mut reg_type = 0u32;
        let mut len = 0u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                ptr::null_mut(),
                &mut reg_type,
                ptr::null_mut(),
                &mut len,
            )
        };
        if rc != ERROR_SUCCESS
            || len == 0
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
        {
            return String::new();
        }
        let mut buf = vec![0u8; len as usize + 2];
        let mut len2 = buf.len() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr(),
                &mut len2,
            )
        };
        if rc != ERROR_SUCCESS && rc != ERROR_MORE_DATA {
            return String::new();
        }
        let usable = (len2 as usize).min(buf.len());
        let mut units = Vec::with_capacity(usable / 2);
        for chunk in buf[..usable].chunks_exact(2) {
            units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        from_wide_units(&units).trim().to_string()
    }

    fn query_dword(key: Hkey, value: &str) -> u32 {
        let name = wide(value);
        let mut reg_type = 0u32;
        let mut data = 0u32;
        let mut len = 4u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                ptr::null_mut(),
                &mut reg_type,
                &mut data as *mut u32 as *mut u8,
                &mut len,
            )
        };
        if rc == ERROR_SUCCESS && reg_type == REG_DWORD {
            data
        } else {
            0
        }
    }

    fn read_entries_under(
        hive_label: &str,
        hive: Hkey,
        subkey: &str,
        out: &mut Vec<UninstallEntry>,
        max: usize,
    ) {
        let sub = wide(subkey);
        let mut root: Hkey = ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(hive, sub.as_ptr(), 0, KEY_READ, &mut root) };
        if rc != ERROR_SUCCESS {
            return;
        }
        let mut index = 0u32;
        while out.len() < max {
            let mut name_buf = vec![0u16; 512];
            let mut name_len = name_buf.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(
                    root,
                    index,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            index += 1;
            if rc != ERROR_SUCCESS {
                break;
            }
            let child_name = from_wide_units(&name_buf[..name_len as usize]);
            let child_w = wide(&child_name);
            let mut child: Hkey = ptr::null_mut();
            let rc = unsafe { RegOpenKeyExW(root, child_w.as_ptr(), 0, KEY_READ, &mut child) };
            if rc != ERROR_SUCCESS {
                continue;
            }
            let system_component = query_dword(child, "SystemComponent");
            let parent_key = query_string(child, "ParentKeyName");
            let release_type = query_string(child, "ReleaseType").to_ascii_lowercase();
            let display_name = query_string(child, "DisplayName");
            let lower_name = display_name.to_ascii_lowercase();
            let skip_type = matches!(
                release_type.as_str(),
                "security update" | "update" | "hotfix" | "service pack"
            );
            let skip_name = lower_name.starts_with("update for ")
                || lower_name.starts_with("security update for ")
                || lower_name.starts_with("hotfix for ");
            if system_component != 1 && parent_key.is_empty() && !skip_type && !skip_name {
                let install_location = query_string(child, "InstallLocation");
                let uninstall_string = query_string(child, "UninstallString");
                if !display_name.is_empty()
                    || !install_location.is_empty()
                    || !uninstall_string.is_empty()
                {
                    out.push(UninstallEntry {
                        name: if display_name.is_empty() {
                            child_name.clone()
                        } else {
                            display_name
                        },
                        publisher: query_string(child, "Publisher"),
                        version: query_string(child, "DisplayVersion"),
                        install_location,
                        uninstall_string,
                        quiet_uninstall_string: query_string(child, "QuietUninstallString"),
                        registry_path: format!("{hive_label}\\{subkey}\\{child_name}"),
                    });
                }
            }
            unsafe {
                RegCloseKey(child);
            }
        }
        unsafe {
            RegCloseKey(root);
        }
    }

    pub(super) fn read_uninstall_entries() -> Vec<UninstallEntry> {
        let mut out = Vec::new();
        let max = super::MAX_REGISTRY_ENTRIES;
        read_entries_under(
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            &mut out,
            max,
        );
        read_entries_under(
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            &mut out,
            max,
        );
        read_entries_under(
            "HKCU",
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            &mut out,
            max,
        );
        out
    }
}

fn read_uninstall_entries() -> Vec<UninstallEntry> {
    #[cfg(target_os = "windows")]
    {
        win_uninstall::read_uninstall_entries()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

fn is_protected_name(name: &str) -> bool {
    let cleaned = name
        .trim()
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    cleaned == "." || cleaned == ".." || PROTECTED_NAMES.contains(&cleaned.as_str())
}

fn is_link_like(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn is_hidden_or_system(name: &str, meta: &fs::Metadata) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & (0x2 | 0x4) != 0 {
            return true;
        }
    }
    let _ = meta;
    false
}

fn tokenize(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in text.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.into_iter()
        .filter(|t| t.len() >= 3 && !GENERIC_TOKENS.contains(&t.as_str()))
        .collect()
}

fn token_compact(text: &str) -> String {
    tokenize(text).concat()
}

fn name_matches_fields(target: &str, fields: &[&str]) -> bool {
    let toks = tokenize(target);
    let compact = token_compact(target);
    if compact.is_empty() {
        return false;
    }
    for field in fields {
        if field.is_empty() {
            continue;
        }
        let field_toks = tokenize(field);
        if toks.iter().any(|t| field_toks.contains(t)) {
            return true;
        }
        let field_compact = token_compact(field);
        if field_compact.is_empty() {
            continue;
        }
        if compact.len() >= 4 && field_compact.contains(&compact) {
            return true;
        }
        if field_compact.len() >= 4 && compact.contains(&field_compact) {
            return true;
        }
    }
    false
}

fn target_name(name: &str, is_dir: bool) -> String {
    if is_dir {
        name.to_string()
    } else {
        Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(name)
            .to_string()
    }
}

fn is_absolute_path_str(raw: &str) -> bool {
    let path = Path::new(raw);
    if path.is_absolute() {
        return true;
    }
    let bytes = raw.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || raw.starts_with(r"\\")
}

fn extract_uninstaller(command: &str) -> String {
    let cmd = command.trim();
    if cmd.is_empty() || cmd.to_ascii_lowercase().starts_with("msiexec") {
        return String::new();
    }
    if let Some(rest) = cmd.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            if end > 0 {
                return rest[..end].trim().to_string();
            }
        }
    }
    let lower = cmd.to_ascii_lowercase();
    for ext in [".exe", ".bat", ".cmd", ".com", ".msi"] {
        if let Some(pos) = lower.find(ext) {
            let end = pos + ext.len();
            let next_ok = cmd[end..]
                .chars()
                .next()
                .map(|c| c.is_whitespace())
                .unwrap_or(true);
            if next_ok {
                return cmd[..end].trim_matches('"').to_string();
            }
        }
    }
    let token = cmd.split_whitespace().next().unwrap_or("").trim_matches('"');
    if is_absolute_path_str(token) {
        token.to_string()
    } else {
        String::new()
    }
}

fn orphan_reason(entry: &UninstallEntry) -> String {
    let mut reasons: Vec<&'static str> = Vec::new();
    let location = entry.install_location.trim().trim_matches('"');
    if !location.is_empty() && !Path::new(location).exists() {
        reasons.push("Install location not found");
    }
    let mut uninstaller = extract_uninstaller(&entry.uninstall_string);
    if uninstaller.is_empty() {
        uninstaller = extract_uninstaller(&entry.quiet_uninstall_string);
    }
    if !uninstaller.is_empty()
        && is_absolute_path_str(&uninstaller)
        && !Path::new(&uninstaller).exists()
    {
        reasons.push("Uninstaller not found");
    }
    reasons.join("; ")
}

fn strip_unc_prefix(value: &str) -> String {
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = value.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        value.to_string()
    }
}

fn clean_path(path: &Path) -> PathBuf {
    PathBuf::from(strip_unc_prefix(&path.to_string_lossy()))
}

fn norm_key(path: &Path) -> String {
    let raw = strip_unc_prefix(&path.to_string_lossy());
    let slashes = if cfg!(target_os = "windows") {
        raw.replace('/', "\\")
    } else {
        raw
    };
    let trimmed = slashes.trim_end_matches(['\\', '/']).to_string();
    if cfg!(target_os = "windows") {
        trimmed.to_lowercase()
    } else {
        trimmed
    }
}

fn leftover_roots() -> Vec<PathBuf> {
    let override_raw = std::env::var("FMA_CLEANER_LEFTOVER_ROOTS").unwrap_or_default();
    let raw_paths: Vec<String> = if !override_raw.trim().is_empty() {
        std::env::split_paths(&override_raw)
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    } else if cfg!(target_os = "windows") {
        let appdata = std::env::var("APPDATA").unwrap_or_default();
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let mut programdata = std::env::var("PROGRAMDATA").unwrap_or_default();
        if programdata.trim().is_empty() {
            programdata = r"C:\ProgramData".to_string();
        }
        [appdata, local, programdata]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect()
    } else {
        Vec::new()
    };

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in raw_paths {
        let cleaned = raw.trim().trim_matches('"');
        if cleaned.is_empty() {
            continue;
        }
        let path = PathBuf::from(cleaned);
        if !is_absolute_path_str(cleaned) {
            continue;
        }
        let resolved = fs::canonicalize(&path)
            .map(|p| clean_path(&p))
            .unwrap_or_else(|_| clean_path(&path));
        if seen.insert(norm_key(&resolved)) {
            roots.push(resolved);
        }
    }
    roots
}

fn bounded_dir_size(root: &Path, deadline: Instant, budget: &mut usize) -> (u64, bool) {
    let mut total = 0u64;
    let mut files = 0usize;
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 1)];
    while let Some((current, depth)) = stack.pop() {
        if Instant::now() >= deadline || *budget >= MAX_WALK_ENTRIES_TOTAL {
            truncated = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&current) else {
            continue;
        };
        for entry in rd.flatten() {
            if Instant::now() >= deadline
                || *budget >= MAX_WALK_ENTRIES_TOTAL
                || files >= MAX_WALK_ENTRIES_PER_FOLDER
            {
                truncated = true;
                break;
            }
            *budget += 1;
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link_like(&meta) {
                continue;
            }
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if SKIP_DIR_NAMES.contains(&name.as_str()) {
                    continue;
                }
                if depth < MAX_WALK_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
                files += 1;
            }
        }
    }
    (total, truncated)
}

#[derive(Clone)]
struct LeftoverCandidate {
    name: String,
    path: String,
    root: String,
    kind: String,
    size: u64,
    modified_ms: u64,
    reason: String,
    confidence: String,
    matched_app: String,
}

fn scan_leftovers_inner(
    platform_label: &str,
    supported: bool,
    roots: &[PathBuf],
    entries: &[UninstallEntry],
) -> Value {
    let started = Instant::now();
    let deadline = started + SCAN_BUDGET;

    let mut orphan_rows: Vec<Value> = Vec::new();
    let mut installed_entries: Vec<&UninstallEntry> = Vec::new();
    let mut missing_install_orphans: Vec<&UninstallEntry> = Vec::new();
    let mut orphan_total = 0usize;
    for entry in entries {
        let location = entry.install_location.trim().trim_matches('"');
        let install_missing = !location.is_empty() && !Path::new(location).exists();
        let reason = orphan_reason(entry);
        if !reason.is_empty() {
            orphan_total += 1;
            if orphan_rows.len() < MAX_ORPHAN_ENTRIES {
                orphan_rows.push(json!({
                    "name": entry.name,
                    "publisher": entry.publisher,
                    "version": entry.version,
                    "install_location": location,
                    "uninstall_string": entry.uninstall_string,
                    "reason": reason,
                    "registry_path": entry.registry_path,
                }));
            }
        }
        if !install_missing {
            installed_entries.push(entry);
        } else {
            missing_install_orphans.push(entry);
        }
    }
    orphan_rows.sort_by(|a, b| {
        let na = a["name"].as_str().unwrap_or("").to_ascii_lowercase();
        let nb = b["name"].as_str().unwrap_or("").to_ascii_lowercase();
        na.cmp(&nb).then_with(|| {
            let pa = a["registry_path"].as_str().unwrap_or("").to_ascii_lowercase();
            let pb = b["registry_path"].as_str().unwrap_or("").to_ascii_lowercase();
            pa.cmp(&pb)
        })
    });

    let mut candidates: Vec<LeftoverCandidate> = Vec::new();
    let mut truncated = false;
    let mut budget: usize = 0;
    let mut total_candidates = 0usize;
    let mut total_bytes = 0u64;

    if supported {
        'roots: for root in roots {
            if Instant::now() >= deadline || budget >= MAX_WALK_ENTRIES_TOTAL {
                truncated = true;
                break;
            }
            let Ok(rd) = fs::read_dir(root) else {
                continue;
            };
            let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            children.sort_by(|a, b| {
                a.file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .cmp(&b.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
            });
            for child in children {
                if Instant::now() >= deadline || budget >= MAX_WALK_ENTRIES_TOTAL {
                    truncated = true;
                    break 'roots;
                }
                let name = child
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if name.is_empty() || is_protected_name(&name) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(&child) else {
                    continue;
                };
                if is_link_like(&meta) || is_hidden_or_system(&name, &meta) {
                    continue;
                }
                let is_dir = meta.is_dir();
                let is_file = meta.is_file();
                if !is_dir && !is_file {
                    continue;
                }
                let target = target_name(&name, is_dir);
                let matched_installed = installed_entries.iter().any(|entry| {
                    name_matches_fields(&target, &[&entry.name, &entry.publisher])
                });
                if matched_installed {
                    continue;
                }
                let orphan_hit = missing_install_orphans.iter().find(|entry| {
                    name_matches_fields(&target, &[&entry.name, &entry.publisher])
                });
                if is_file && orphan_hit.is_none() {
                    continue;
                }
                let entry_truncated;
                let size;
                if is_dir {
                    let (bytes, hit) = bounded_dir_size(&child, deadline, &mut budget);
                    entry_truncated = hit;
                    size = bytes;
                } else {
                    entry_truncated = false;
                    size = meta.len();
                    budget += 1;
                }
                if entry_truncated {
                    truncated = true;
                }
                let (confidence, reason, matched_app) = match orphan_hit {
                    Some(orphan) => (
                        "likely".to_string(),
                        format!(
                            "Matches uninstalled app \"{}\" (install location missing)",
                            if orphan.name.is_empty() {
                                &name
                            } else {
                                &orphan.name
                            }
                        ),
                        orphan.name.clone(),
                    ),
                    None => (
                        "review".to_string(),
                        "No matching installed program in the Uninstall registry".to_string(),
                        String::new(),
                    ),
                };
                total_candidates += 1;
                total_bytes = total_bytes.saturating_add(size);
                if candidates.len() < MAX_LEFTOVER_ENTRIES {
                    candidates.push(LeftoverCandidate {
                        name,
                        path: child.to_string_lossy().to_string(),
                        root: root.to_string_lossy().to_string(),
                        kind: if is_dir { "dir" } else { "file" }.to_string(),
                        size,
                        modified_ms: modified_ms(&meta),
                        reason,
                        confidence,
                        matched_app,
                    });
                }
            }
        }
    }

    candidates.sort_by(|a, b| {
        let a_likely = a.confidence == "likely";
        let b_likely = b.confidence == "likely";
        b_likely
            .cmp(&a_likely)
            .then_with(|| b.size.cmp(&a.size))
            .then_with(|| a.path.to_ascii_lowercase().cmp(&b.path.to_ascii_lowercase()))
    });
    let entries_json: Vec<Value> = candidates
        .into_iter()
        .map(|c| {
            json!({
                "name": c.name,
                "path": c.path,
                "root": c.root,
                "kind": c.kind,
                "size": c.size,
                "modified_ms": c.modified_ms,
                "reason": c.reason,
                "confidence": c.confidence,
                "matched_app": c.matched_app,
            })
        })
        .collect();

    let scanned_roots: Vec<String> = if supported {
        roots
            .iter()
            .map(|r| r.to_string_lossy().to_string())
            .collect()
    } else {
        Vec::new()
    };

    json!({
        "platform": platform_label,
        "supported": supported,
        "message": if supported { "" } else { "Leftover cleanup is only available on Windows desktop." },
        "scanned_roots": scanned_roots,
        "installed_apps": installed_entries.len(),
        "orphan_entries": orphan_rows,
        "orphan_entries_total": orphan_total,
        "entries": entries_json,
        "entries_total": total_candidates,
        "total_bytes": total_bytes,
        "truncated": truncated,
        "scan_ms": started.elapsed().as_millis() as u64,
    })
}

/// `GET /api/cleaner/leftovers` — read-only Windows leftover and orphan registry scan.
pub async fn cleaner_leftovers() -> Response {
    let result = tokio::task::spawn_blocking(|| {
        let override_set = std::env::var("FMA_CLEANER_LEFTOVER_ROOTS")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        let platform_windows = cfg!(target_os = "windows");
        let supported = platform_windows || override_set;
        let platform_label = if platform_windows { "windows" } else { "other" };
        if !supported {
            return scan_leftovers_inner(platform_label, false, &[], &[]);
        }
        let roots = leftover_roots();
        let entries = read_uninstall_entries();
        scan_leftovers_inner(platform_label, true, &roots, &entries)
    })
    .await;
    match result {
        Ok(value) => Json(value).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cleaner worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct CleanerLeftoverDeleteReq {
    #[serde(default)]
    pub paths: Vec<String>,
}

fn validate_leftover_paths_with(
    raw_paths: &[String],
    roots: &[PathBuf],
) -> Result<Vec<String>, (StatusCode, String)> {
    if raw_paths.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No paths provided".to_string()));
    }
    if raw_paths.len() > MAX_DELETE_PATHS {
        return Err((
            StatusCode::BAD_REQUEST,
            "Too many leftover paths selected".to_string(),
        ));
    }
    if roots.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Leftover cleanup is only available on Windows desktop.".to_string(),
        ));
    }
    let root_keys: HashSet<String> = roots
        .iter()
        .map(|r| {
            let real = fs::canonicalize(r)
                .map(|p| clean_path(&p))
                .unwrap_or_else(|_| clean_path(r));
            norm_key(&real)
        })
        .collect();
    let mut validated: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err((StatusCode::BAD_REQUEST, "Invalid leftover path".to_string()));
        }
        if !is_absolute_path_str(trimmed) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Leftover path must be absolute".to_string(),
            ));
        }
        let path = PathBuf::from(trimmed);
        let Some(parent) = path.parent() else {
            return Err((
                StatusCode::BAD_REQUEST,
                "Cannot delete a drive root".to_string(),
            ));
        };
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return Err((StatusCode::BAD_REQUEST, "Invalid leftover path".to_string()));
        };
        let name = name.to_string();
        if is_protected_name(&name) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Protected system folder cannot be removed".to_string(),
            ));
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err((StatusCode::NOT_FOUND, format!("Item not found: {name}")));
            }
            Err(_) => return Err((StatusCode::BAD_REQUEST, "Invalid leftover path".to_string())),
        };
        if is_link_like(&meta) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Links cannot be removed as leftovers".to_string(),
            ));
        }
        if is_hidden_or_system(&name, &meta) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Hidden or system items cannot be removed".to_string(),
            ));
        }
        let parent_real = fs::canonicalize(parent)
            .map(|p| clean_path(&p))
            .unwrap_or_else(|_| clean_path(parent));
        if !root_keys.contains(&norm_key(&parent_real)) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Path is not a direct child of an allowed leftover root".to_string(),
            ));
        }
        let full = parent_real.join(&name);
        let key = norm_key(&full);
        if seen.insert(key) {
            validated.push(full.to_string_lossy().to_string());
        }
    }
    Ok(validated)
}

/// `POST /api/cleaner/leftovers/delete` — validates direct app-data children and always trashes them.
pub async fn cleaner_leftovers_delete(
    State(state): State<crate::system::AppState>,
    Json(req): Json<CleanerLeftoverDeleteReq>,
) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        let roots = leftover_roots();
        let paths = validate_leftover_paths_with(&req.paths, &roots)?;
        crate::fs_manager::delete_paths_sync(&state, &paths, true)
    })
    .await;
    match result {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err((status, message))) => json_error(status, &message),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cleaner worker failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_entry(
        name: &str,
        publisher: &str,
        install_location: &str,
        uninstall_string: &str,
    ) -> UninstallEntry {
        UninstallEntry {
            name: name.to_string(),
            publisher: publisher.to_string(),
            version: "1.0".to_string(),
            install_location: install_location.to_string(),
            uninstall_string: uninstall_string.to_string(),
            quiet_uninstall_string: String::new(),
            registry_path: format!(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{name}"),
        }
    }

    #[test]
    fn uninstaller_extraction_and_orphan_reasons() {
        assert_eq!(
            extract_uninstaller(r#""C:\Program Files\App\uninstall.exe" /S"#),
            r"C:\Program Files\App\uninstall.exe"
        );
        assert_eq!(
            extract_uninstaller(r"C:\Program Files\App\uninstall.exe /S"),
            r"C:\Program Files\App\uninstall.exe"
        );
        assert_eq!(
            extract_uninstaller("MsiExec.exe /X{1234}"),
            ""
        );
    }

    #[test]
    fn leftover_scan_matches_installed_and_flags_orphans() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("Roaming");
        fs::create_dir_all(root.join("Acme Editor")).unwrap();
        fs::create_dir_all(root.join("Acme Corp")).unwrap();
        fs::create_dir_all(root.join("OldStuff")).unwrap();
        fs::write(root.join("OldStuff").join("old.bin"), vec![0u8; 700]).unwrap();
        fs::create_dir_all(root.join("OrphanApp")).unwrap();
        fs::write(root.join("OrphanApp").join("data.bin"), vec![0u8; 300]).unwrap();
        fs::create_dir_all(root.join("Microsoft")).unwrap();
        fs::create_dir_all(root.join("npm-cache")).unwrap();
        fs::write(root.join("OrphanApp.log"), vec![0u8; 50]).unwrap();
        fs::write(root.join("random.txt"), vec![0u8; 80]).unwrap();

        let installed_dir = tmp.path().join("Program Files").join("Acme Editor");
        fs::create_dir_all(&installed_dir).unwrap();
        let uninstaller = installed_dir.join("uninstall.exe");
        fs::write(&uninstaller, b"u").unwrap();
        let entries = vec![
            make_entry(
                "Acme Editor",
                "Acme Corp",
                &installed_dir.to_string_lossy(),
                &format!("\"{}\" /S", uninstaller.display()),
            ),
            make_entry(
                "OrphanApp",
                "Orphan Labs",
                &tmp.path().join("Gone").join("OrphanApp").to_string_lossy(),
                &format!(
                    "\"{}\"",
                    tmp.path().join("Gone").join("OrphanApp").join("uninstall.exe").display()
                ),
            ),
        ];

        let result = scan_leftovers_inner("windows", true, &[root.clone()], &entries);
        assert_eq!(result["supported"], true);
        assert_eq!(result["platform"], "windows");
        assert_eq!(result["installed_apps"], 1);
        assert_eq!(result["entries_total"], 3);
        let rows = result["entries"].as_array().unwrap();
        let names: Vec<String> = rows
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(rows.len(), 3);
        assert!(names.contains(&"OldStuff".to_string()));
        assert!(names.contains(&"OrphanApp".to_string()));
        assert!(names.contains(&"OrphanApp.log".to_string()));
        assert!(!names.contains(&"Acme Editor".to_string()));
        assert!(!names.contains(&"Acme Corp".to_string()));
        assert!(!names.contains(&"Microsoft".to_string()));
        assert!(!names.contains(&"npm-cache".to_string()));
        assert!(!names.contains(&"random.txt".to_string()));
        assert_eq!(result["total_bytes"], 700 + 300 + 50);
        assert_eq!(rows[0]["confidence"], "likely");
        assert_eq!(rows[1]["confidence"], "likely");
        let orphans = result["orphan_entries"].as_array().unwrap();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0]["name"], "OrphanApp");
        assert!(orphans[0]["reason"]
            .as_str()
            .unwrap()
            .contains("Install location not found"));
        assert!(orphans[0]["reason"]
            .as_str()
            .unwrap()
            .contains("Uninstaller not found"));
    }

    #[test]
    fn leftover_delete_validation_requires_direct_child() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("Roaming");
        fs::create_dir_all(root.join("OldStuff")).unwrap();
        fs::create_dir_all(root.join("OldStuff").join("nested")).unwrap();
        fs::create_dir_all(root.join("Microsoft")).unwrap();
        fs::create_dir_all(tmp.path().join("Outside")).unwrap();
        let roots = vec![root.clone()];

        let ok = validate_leftover_paths_with(&[root.join("OldStuff").to_string_lossy().to_string()], &roots);
        assert_eq!(ok.unwrap().len(), 1);

        let nested = validate_leftover_paths_with(
            &[root.join("OldStuff").join("nested").to_string_lossy().to_string()],
            &roots,
        );
        assert_eq!(nested.unwrap_err().0, StatusCode::BAD_REQUEST);

        let protected =
            validate_leftover_paths_with(&[root.join("Microsoft").to_string_lossy().to_string()], &roots);
        assert_eq!(protected.unwrap_err().0, StatusCode::BAD_REQUEST);

        let outside = validate_leftover_paths_with(
            &[tmp.path().join("Outside").to_string_lossy().to_string()],
            &roots,
        );
        assert_eq!(outside.unwrap_err().0, StatusCode::BAD_REQUEST);

        let missing =
            validate_leftover_paths_with(&[root.join("missing").to_string_lossy().to_string()], &roots);
        assert_eq!(missing.unwrap_err().0, StatusCode::NOT_FOUND);

        let empty = validate_leftover_paths_with(&[], &roots);
        assert_eq!(empty.unwrap_err().0, StatusCode::BAD_REQUEST);
    }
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
