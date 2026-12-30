//! Local filename index and structured search-as-you-type matching
//! `backend/services/fs_index.py` (Phase C, Module 3).
//!
//! Persists a compact JSON cache of filesystem entries under the user cache directory (no admin
//! rights). Search supports structured filters (`type:`, `ext:`, `size:`, `modified:`,
//! `content:`) plus plain filename terms. When a folder is outside the indexed roots, search
//! falls back to a bounded live directory scan so results stay instant without requiring opt-in
//! indexing.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{Duration as ChronoDuration, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{atomic_write, has_unsafe_path_component};
use crate::fs_manager;
use crate::system::AppState;

pub const INDEX_SCHEMA_VERSION: &str = "1";
pub const MAX_SCAN_ENTRIES: usize = 50_000;
pub const MAX_SCAN_DEPTH: usize = 24;
pub const MAX_SEARCH_LIMIT: usize = 1000;
pub const DEFAULT_SEARCH_LIMIT: usize = 200;
const CONTENT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const CONTENT_MAX_FILES: usize = 600;
const CONTENT_SEARCH_BUDGET_SEC: f32 = 2.5;
const MAX_INDEX_ROOTS: usize = 16;
const INCREMENTAL_DEBOUNCE_MS: u64 = 800;
const LIVE_SCAN_BUDGET_SEC: f32 = 4.5;

const TEXT_SEARCH_EXTS: &[&str] = &[
    "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "xml", "html", "htm", "css", "scss", "js", "jsx", "ts", "tsx",
    "rs", "py", "rb", "go", "java", "kt", "c", "h", "cc", "cpp", "hpp", "cs", "php",
    "sh", "bat", "ps1", "sql", "vue", "svelte", "tex",
];

const TYPE_ALIASES: &[(&str, &str)] = &[
    ("video", "video"), ("videos", "video"), ("movie", "video"), ("movies", "video"),
    ("audio", "audio"), ("music", "audio"), ("sound", "audio"),
    ("image", "image"), ("images", "image"), ("photo", "image"), ("photos", "image"),
    ("picture", "image"), ("pictures", "image"), ("img", "image"),
    ("pdf", "pdf"), ("pdfs", "pdf"),
    ("archive", "archive"), ("archives", "archive"), ("zip", "archive"), ("compressed", "archive"),
    ("text", "text"), ("doc", "document"), ("docs", "document"), ("document", "document"),
    ("documents", "document"), ("note", "text"), ("notes", "text"),
    ("folder", "folder"), ("folders", "folder"), ("dir", "folder"), ("dirs", "folder"),
    ("directory", "folder"), ("directories", "folder"),
    ("file", "file"), ("files", "file"),
];

type ApiResult<T> = Result<T, (StatusCode, String)>;

fn err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, String) {
    (status, msg.into())
}

// ---------------------------------------------------------------------------
// Paths / config
// ---------------------------------------------------------------------------

pub fn index_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("FASTMOJO_FS_INDEX_DIR") {
        if !override_dir.trim().is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    if cfg!(windows) {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        base.join("FastMojoApp").join("fs_index")
    } else {
        let base = std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"));
        base.join("FastMojoApp").join("fs_index")
    }
}

fn config_path() -> PathBuf {
    index_dir().join("config.json")
}

fn cache_path() -> PathBuf {
    index_dir().join("index.cache.json")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexConfig {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default = "default_true")]
    content_search: bool,
}

fn default_true() -> bool {
    true
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            roots: Vec::new(),
            content_search: true,
        }
    }
}

fn load_config() -> IndexConfig {
    let path = config_path();
    let raw = fs::read_to_string(&path).ok();
    let mut cfg: IndexConfig = raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let mut roots: Vec<String> = Vec::new();
    for item in cfg.roots {
        let t = item.trim().to_string();
        if !t.is_empty() && !roots.contains(&t) {
            roots.push(t);
        }
    }
    cfg.roots = roots;
    cfg
}

fn save_config(cfg: &IndexConfig) -> std::io::Result<()> {
    let dir = index_dir();
    fs::create_dir_all(&dir)?;
    let body = serde_json::to_vec_pretty(&IndexConfig {
        enabled: cfg.enabled,
        roots: cfg.roots.clone(),
        content_search: cfg.content_search,
    })
    .map_err(std::io::Error::other)?;
    atomic_write(&config_path(), &body)
}

fn normalize_roots(raw_roots: &[String]) -> ApiResult<Vec<String>> {
    let mut roots: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in raw_roots {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("::") || trimmed.to_ascii_lowercase().starts_with("nas://") {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Index roots must be local folders",
            ));
        }
        let path = fs_manager::validate_fs_path(trimmed).map_err(|st| (st, "Invalid path".to_string()))?;
        if !path.exists() || !path.is_dir() {
            return Err(err(
                StatusCode::NOT_FOUND,
                format!("Folder not found: {}", path.to_string_lossy()),
            ));
        }
        let key = norm_key(&path.to_string_lossy());
        if seen.contains(&key) {
            continue;
        }
        seen.insert(key);
        roots.push(path.to_string_lossy().to_string());
        if roots.len() >= MAX_INDEX_ROOTS {
            break;
        }
    }
    Ok(roots)
}

/// Normalized path key: forward slashes, no trailing separator, lowercased on Windows.
fn norm_key(raw: &str) -> String {
    let mut s = raw.replace('\\', "/");
    while s.len() > 3 && s.ends_with('/') {
        s.pop();
    }
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

fn path_prefix_key(raw: &str) -> String {
    let mut k = norm_key(raw);
    if !k.ends_with('/') {
        k.push('/');
    }
    k
}

// ---------------------------------------------------------------------------
// Entry model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexEntry {
    path: String,
    name: String,
    is_dir: bool,
    size: u64,
    modified_ms: i64,
    created_ms: i64,
    ext: String,
    kind: String,
    mime: String,
    hidden: bool,
    readonly: bool,
}

impl IndexEntry {
    fn to_json(&self) -> Value {
        json!({
            "id": self.path,
            "path": self.path,
            "name": self.name,
            "is_dir": self.is_dir,
            "is_symlink": false,
            "size": self.size,
            "modified_ms": self.modified_ms,
            "created_ms": self.created_ms,
            "ext": self.ext,
            "kind": self.kind,
            "mime": self.mime,
            "hidden": self.hidden,
            "readonly": self.readonly,
        })
    }
}

fn ms_from_time(t: Result<SystemTime, std::io::Error>) -> i64 {
    t.ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn entry_from_meta(path: &Path, meta: Option<&fs::Metadata>, is_dir: bool) -> IndexEntry {
    let path_str = path.to_string_lossy().to_string();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path_str.clone());
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    let mime = if is_dir {
        "inode/directory".to_string()
    } else {
        fs_manager::mime_for(path, false).to_string()
    };
    let modified_ms = meta.map(|m| ms_from_time(m.modified())).unwrap_or(0);
    let created_ms = meta
        .map(|m| {
            let c = ms_from_time(m.created());
            if c != 0 { c } else { modified_ms }
        })
        .unwrap_or(0);
    let readonly = meta.map(|m| m.permissions().readonly()).unwrap_or(false);
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut hidden = name.starts_with('.');
    #[cfg(windows)]
    if let Some(m) = meta {
        use std::os::windows::fs::MetadataExt;
        let attrs = m.file_attributes();
        if attrs & 0x2 != 0 || attrs & 0x4 != 0 {
            hidden = true;
        }
    }
    let _ = meta;
    IndexEntry {
        path: path_str,
        name: name.clone(),
        is_dir,
        size: if is_dir {
            0
        } else {
            meta.map(|m| m.len()).unwrap_or(0)
        },
        modified_ms,
        created_ms,
        ext,
        kind: fs_manager::entry_kind(&name, is_dir).to_string(),
        mime,
        hidden,
        readonly,
    }
}

// ---------------------------------------------------------------------------
// Scanning / persistence
// ---------------------------------------------------------------------------

fn scan_subtree(
    root_path: &str,
    max_entries: usize,
    max_depth: usize,
    deadline: Option<Instant>,
) -> (Vec<IndexEntry>, bool) {
    let mut rows: Vec<IndexEntry> = Vec::new();
    let mut truncated = false;
    let root = Path::new(root_path);
    if !root.is_dir() {
        return (rows, truncated);
    }
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((current, depth)) = stack.pop() {
        if rows.len() >= max_entries {
            truncated = true;
            break;
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            truncated = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&current) else { continue };
        for item in rd.flatten() {
            if rows.len() >= max_entries {
                truncated = true;
                break;
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                truncated = true;
                break;
            }
            let p = item.path();
            let Ok(lmeta) = fs::symlink_metadata(&p) else { continue };
            let is_link = lmeta.file_type().is_symlink();
            let is_dir = lmeta.is_dir();
            rows.push(entry_from_meta(&p, Some(&lmeta), is_dir));
            if is_dir && !is_link && depth < max_depth {
                stack.push((p, depth + 1));
            }
        }
    }
    (rows, truncated)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    schema: String,
    #[serde(default)]
    last_built_ms: i64,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    entries: Vec<IndexEntry>,
}

#[derive(Default)]
struct Runtime {
    dir: String,
    building: bool,
    error: Option<String>,
    progress: usize,
    started: Option<Instant>,
    elapsed_ms: u64,
    entry_count: usize,
    truncated: bool,
    last_built_ms: i64,
    roots: Vec<String>,
    loaded: Option<(SystemTime, Arc<CacheFile>)>,
}

fn runtime() -> &'static Mutex<Runtime> {
    static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(|| Mutex::new(Runtime::default()))
}

fn ensure_runtime_dir(rt: &mut Runtime) {
    let current = index_dir().to_string_lossy().to_string();
    if rt.dir != current {
        *rt = Runtime::default();
        rt.dir = current;
    }
}

fn epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

fn load_cache() -> Option<Arc<CacheFile>> {
    let path = cache_path();
    let mtime = file_mtime(&path)?;
    {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        ensure_runtime_dir(&mut rt);
        if let Some((cached_mtime, cache)) = &rt.loaded {
            if *cached_mtime == mtime {
                return Some(cache.clone());
            }
        }
    }
    let body = fs::read(&path).ok()?;
    let cache: CacheFile = serde_json::from_slice(&body).ok()?;
    let arc = Arc::new(cache);
    let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
    ensure_runtime_dir(&mut rt);
    rt.loaded = Some((mtime, arc.clone()));
    Some(arc)
}

fn write_cache_atomic(cache: &CacheFile) -> std::io::Result<()> {
    let dir = index_dir();
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(
        "index.{}.tmp.json",
        std::process::id()
    ));
    {
        let file = File::create(&tmp)?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, cache).map_err(std::io::Error::other)?;
        writer.flush()?;
    }
    fs::rename(&tmp, cache_path())
}

fn run_build(roots: Vec<String>) {
    let started = Instant::now();
    let dir = index_dir();
    let _ = fs::create_dir_all(&dir);
    let mut entries: Vec<IndexEntry> = Vec::new();
    let mut truncated = false;
    let per_root = std::cmp::max(1000, MAX_SCAN_ENTRIES / std::cmp::max(1, roots.len()));
    for root in &roots {
        if entries.len() >= MAX_SCAN_ENTRIES {
            truncated = true;
            break;
        }
        let budget = per_root.min(MAX_SCAN_ENTRIES - entries.len());
        let (rows, root_trunc) = scan_subtree(root, budget, MAX_SCAN_DEPTH, None);
        entries.extend(rows);
        truncated = truncated || root_trunc;
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        ensure_runtime_dir(&mut rt);
        rt.progress = entries.len();
    }
    let now = epoch_ms();
    let cache = CacheFile {
        schema: INDEX_SCHEMA_VERSION.to_string(),
        last_built_ms: now,
        truncated,
        roots: roots.clone(),
        entries,
    };
    let elapsed_ms = started.elapsed().as_millis() as i64;
    match write_cache_atomic(&cache) {
        Ok(()) => {
            let mtime = file_mtime(&cache_path()).unwrap_or_else(SystemTime::now);
            let count = cache.entries.len();
            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            ensure_runtime_dir(&mut rt);
            rt.building = false;
            rt.error = None;
            rt.progress = count;
            rt.entry_count = count;
            rt.truncated = truncated;
            rt.elapsed_ms = elapsed_ms.max(0) as u64;
            rt.last_built_ms = now;
            rt.roots = roots;
            rt.loaded = Some((mtime, Arc::new(cache)));
        }
        Err(exc) => {
            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            ensure_runtime_dir(&mut rt);
            rt.building = false;
            rt.error = Some(exc.to_string());
            rt.elapsed_ms = elapsed_ms.max(0) as u64;
        }
    }
}

fn start_build(roots: Vec<String>) -> bool {
    {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        ensure_runtime_dir(&mut rt);
        if rt.building {
            return false;
        }
        rt.building = true;
        rt.error = None;
        rt.progress = 0;
        rt.started = Some(Instant::now());
        rt.roots = roots.clone();
    }
    std::thread::Builder::new()
        .name("fma-fs-index-build".to_string())
        .spawn(move || run_build(roots))
        .is_ok()
}

// ---------------------------------------------------------------------------
// Query parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Filters {
    pub raw: String,
    pub terms: Vec<String>,
    pub types: Vec<String>,
    pub exts: Vec<String>,
    pub sizes: Vec<(String, i64)>,
    pub modified: Vec<(String, i64)>,
    pub content: Vec<String>,
    pub show_hidden: bool,
}

impl Filters {
    fn public(&self) -> Value {
        json!({
            "terms": self.terms,
            "types": self.types,
            "exts": self.exts,
            "sizes": self.sizes.iter().map(|(op, n)| json!([op, n])).collect::<Vec<_>>(),
            "modified": self.modified.iter().map(|(op, n)| json!([op, n])).collect::<Vec<_>>(),
            "content": self.content,
        })
    }
}

fn tokenize(query: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else if c == '"' {
            cur.push('"');
            for c2 in chars.by_ref() {
                cur.push(c2);
                if c2 == '"' {
                    break;
                }
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn parse_size(value: &str) -> Option<(String, i64)> {
    let text = value.trim();
    let (op, rest) = if let Some(r) = text.strip_prefix(">=") {
        (">=", r)
    } else if let Some(r) = text.strip_prefix("<=") {
        ("<=", r)
    } else if let Some(r) = text.strip_prefix('>') {
        (">", r)
    } else if let Some(r) = text.strip_prefix('<') {
        ("<", r)
    } else if let Some(r) = text.strip_prefix('=') {
        ("=", r)
    } else {
        ("=", text)
    };
    let rest = rest.trim();
    let mut num_end = 0usize;
    let bytes = rest.as_bytes();
    while num_end < bytes.len() && (bytes[num_end].is_ascii_digit() || bytes[num_end] == b'.') {
        num_end += 1;
    }
    if num_end == 0 {
        return None;
    }
    let number: f64 = rest[..num_end].parse().ok()?;
    let unit = rest[num_end..].trim().to_ascii_lowercase();
    let mult: f64 = if unit.is_empty() {
        1.0
    } else if unit.starts_with('k') && matches!(&unit[1..], "" | "b" | "i" | "ib") {
        1024.0
    } else if unit.starts_with('m') && matches!(&unit[1..], "" | "b" | "i" | "ib") {
        1024.0 * 1024.0
    } else if unit.starts_with('g') && matches!(&unit[1..], "" | "b" | "i" | "ib") {
        1024.0 * 1024.0 * 1024.0
    } else if unit.starts_with('t') && matches!(&unit[1..], "" | "b" | "i" | "ib") {
        1024.0 * 1024.0 * 1024.0 * 1024.0
    } else {
        return None;
    };
    Some((op.to_string(), (number * mult) as i64))
}

fn local_midnight(date: NaiveDate) -> Option<i64> {
    let naive = date.and_hms_opt(0, 0, 0)?;
    let dt = Local.from_local_datetime(&naive).earliest()?;
    Some(dt.timestamp_millis())
}

fn parse_modified(value: &str, now: chrono::DateTime<Local>) -> Vec<(String, i64)> {
    let text = value.trim().to_ascii_lowercase();
    let today_date = now.date_naive();
    let today = local_midnight(today_date).unwrap_or_else(|| now.timestamp_millis());
    match text.as_str() {
        "today" | "todays" => return vec![(">=".to_string(), today)],
        "yesterday" => {
            let start_date = today_date - ChronoDuration::days(1);
            let start = local_midnight(start_date).unwrap_or(today);
            return vec![(">=".to_string(), start), ("<".to_string(), today)];
        }
        "week" | "7d" => {
            let t = (now - ChronoDuration::days(7)).timestamp_millis();
            return vec![(">=".to_string(), t)];
        }
        "month" | "30d" => {
            let t = (now - ChronoDuration::days(30)).timestamp_millis();
            return vec![(">=".to_string(), t)];
        }
        "year" | "365d" => {
            let t = (now - ChronoDuration::days(365)).timestamp_millis();
            return vec![(">=".to_string(), t)];
        }
        _ => {}
    }
    let (op, rest) = if let Some(r) = text.strip_prefix(">=") {
        (">=", r)
    } else if let Some(r) = text.strip_prefix("<=") {
        ("<=", r)
    } else if let Some(r) = text.strip_prefix('>') {
        (">", r)
    } else if let Some(r) = text.strip_prefix('<') {
        ("<", r)
    } else if let Some(r) = text.strip_prefix('=') {
        ("=", r)
    } else {
        ("=", text.as_str())
    };
    let parts: Vec<&str> = rest.trim().split('-').collect();
    if parts.is_empty() || parts.len() > 3 {
        return Vec::new();
    }
    if parts[0].len() != 4 || !parts[0].chars().all(|c| c.is_ascii_digit()) {
        return Vec::new();
    }
    let year: i32 = match parts[0].parse() {
        Ok(y) => y,
        Err(_) => return Vec::new(),
    };
    let month: u32 = if parts.len() >= 2 {
        if parts[1].is_empty() || parts[1].len() > 2 || !parts[1].chars().all(|c| c.is_ascii_digit()) {
            return Vec::new();
        }
        parts[1].parse().unwrap_or(0)
    } else {
        1
    };
    let day: u32 = if parts.len() == 3 {
        if parts[2].is_empty() || parts[2].len() > 2 || !parts[2].chars().all(|c| c.is_ascii_digit()) {
            return Vec::new();
        }
        parts[2].parse().unwrap_or(0)
    } else {
        1
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return Vec::new();
    };
    let Some(ms) = local_midnight(date) else {
        return Vec::new();
    };
    vec![(op.to_string(), ms)]
}

fn map_type(raw: &str) -> String {
    let low = raw.to_ascii_lowercase();
    TYPE_ALIASES
        .iter()
        .find(|(alias, _)| *alias == low)
        .map(|(_, mapped)| mapped.to_string())
        .unwrap_or(low)
}

fn push_unique(target: &mut Vec<String>, value: String) {
    if !value.is_empty() && !target.contains(&value) {
        target.push(value);
    }
}

/// Parse structured search syntax into normalized filters.
pub fn parse_query(raw_query: &str, now: Option<chrono::DateTime<Local>>) -> Filters {
    let now = now.unwrap_or_else(Local::now);
    let query = raw_query.trim().to_string();
    let mut filters = Filters {
        raw: query.clone(),
        ..Default::default()
    };
    if query.is_empty() {
        return filters;
    }
    for raw_token in tokenize(&query) {
        let token = raw_token.trim_matches('"').to_string();
        if token.is_empty() {
            continue;
        }
        if let Some((key, value)) = token.split_once(':') {
            let key_l = key.to_ascii_lowercase();
            let val = value.trim().trim_matches('"').to_string();
            if !val.is_empty() {
                match key_l.as_str() {
                    "type" => {
                        let mapped = map_type(&val);
                        push_unique(&mut filters.types, mapped);
                        continue;
                    }
                    "ext" | "extension" => {
                        for part in val.split(',') {
                            let ext = part.trim().to_ascii_lowercase().trim_start_matches('.').to_string();
                            if !ext.is_empty() {
                                push_unique(&mut filters.exts, ext);
                            }
                        }
                        continue;
                    }
                    "size" | "bytes" => {
                        if let Some(parsed) = parse_size(&val) {
                            filters.sizes.push(parsed);
                        }
                        continue;
                    }
                    "modified" => {
                        for c in parse_modified(&val, now) {
                            filters.modified.push(c);
                        }
                        continue;
                    }
                    "content" | "contains" => {
                        filters.content.push(val.to_ascii_lowercase());
                        continue;
                    }
                    "name" | "filename" | "file" => {
                        push_unique(&mut filters.terms, val.to_ascii_lowercase());
                        continue;
                    }
                    _ => {}
                }
            }
        }
        push_unique(&mut filters.terms, token.to_ascii_lowercase());
    }
    filters
}

// ---------------------------------------------------------------------------
// Matching / search
// ---------------------------------------------------------------------------

fn compare_int(value: i64, op: &str, threshold: i64) -> bool {
    match op {
        ">" => value > threshold,
        ">=" => value >= threshold,
        "<" => value < threshold,
        "<=" => value <= threshold,
        _ => value == threshold,
    }
}

fn kind_matches(types: &[String], is_dir: bool, kind: &str) -> bool {
    if types.is_empty() {
        return true;
    }
    let mut kinds: Vec<&str> = Vec::new();
    let mut wants_file = false;
    for t in types {
        if t == "folder" {
            kinds.push("folder");
        } else if t == "file" {
            wants_file = true;
        } else {
            kinds.push(t.as_str());
        }
    }
    if is_dir {
        kinds.contains(&"folder")
    } else {
        wants_file || kinds.iter().any(|k| *k == kind)
    }
}

fn entry_matches(entry: &IndexEntry, filters: &Filters) -> bool {
    if !filters.show_hidden && entry.name.starts_with('.') {
        return false;
    }
    let name_lower = entry.name.to_lowercase();
    for term in &filters.terms {
        if !name_lower.contains(&term.to_lowercase()) {
            return false;
        }
    }
    if !kind_matches(&filters.types, entry.is_dir, &entry.kind) {
        let wants_document = !entry.is_dir
            && filters.types.iter().any(|t| t == "document")
            && matches!(
                entry.ext.to_ascii_lowercase().as_str(),
                "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pps" | "ppsx" | "pptm"
                    | "rtf" | "odt" | "ods" | "odp" | "csv" | "txt" | "md" | "markdown"
            );
        if !wants_document {
            return false;
        }
    }
    if !filters.exts.is_empty()
        && (entry.is_dir || !filters.exts.contains(&entry.ext.to_lowercase()))
    {
        return false;
    }
    for (op, threshold) in &filters.sizes {
        if !compare_int(entry.size as i64, op, *threshold) {
            return false;
        }
    }
    for (op, threshold) in &filters.modified {
        if !compare_int(entry.modified_ms, op, *threshold) {
            return false;
        }
    }
    true
}

static CONTENT_GEN: AtomicU64 = AtomicU64::new(0);

fn content_filter(
    candidates: Vec<&IndexEntry>,
    content_terms: &[String],
    limit: usize,
) -> Vec<IndexEntry> {
    if content_terms.is_empty() || candidates.is_empty() {
        return candidates.into_iter().take(limit).cloned().collect();
    }
    let generation = CONTENT_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let deadline = Instant::now() + Duration::from_secs_f32(CONTENT_SEARCH_BUDGET_SEC);
    let terms: Vec<String> = content_terms.iter().map(|t| t.to_lowercase()).collect();
    let eligible: Vec<&IndexEntry> = candidates
        .into_iter()
        .filter(|e| {
            !e.is_dir
                && TEXT_SEARCH_EXTS.contains(&e.ext.to_lowercase().as_str())
                && e.size <= CONTENT_MAX_FILE_BYTES
        })
        .take(CONTENT_MAX_FILES)
        .collect();
    let mut out: Vec<IndexEntry> = Vec::new();
    for entry in eligible {
        if Instant::now() > deadline || CONTENT_GEN.load(Ordering::SeqCst) != generation {
            break;
        }
        let Ok(data) = fs::read(&entry.path) else {
            continue;
        };
        if CONTENT_GEN.load(Ordering::SeqCst) != generation {
            break;
        }
        let text = String::from_utf8_lossy(&data).to_lowercase();
        if terms.iter().all(|t| text.contains(t)) {
            out.push(entry.clone());
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

fn sort_matches(matched: &mut Vec<IndexEntry>) {
    matched.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| norm_key(&a.path).cmp(&norm_key(&b.path)))
    });
}

fn indexed_root_for(path: &str, roots: &[String]) -> Option<String> {
    let norm = norm_key(path);
    for root in roots {
        let root_norm = norm_key(root);
        if norm == root_norm || norm.starts_with(&path_prefix_key(root)) {
            return Some(root.clone());
        }
    }
    None
}

fn search_cache(
    cache: &CacheFile,
    filters: &Filters,
    root_str: Option<&str>,
    limit: usize,
) -> (Vec<IndexEntry>, bool) {
    let root_prefix = root_str.map(path_prefix_key);
    let mut matched: Vec<&IndexEntry> = cache
        .entries
        .iter()
        .filter(|e| {
            if !filters.show_hidden && e.hidden {
                return false;
            }
            if let Some(prefix) = &root_prefix {
                if !norm_key(&e.path).starts_with(prefix) {
                    return false;
                }
            }
            entry_matches(e, filters)
        })
        .collect();
    matched.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| norm_key(&a.path).cmp(&norm_key(&b.path)))
    });
    if !filters.content.is_empty() {
        let candidates: Vec<&IndexEntry> = matched
            .into_iter()
            .take(std::cmp::max(limit, CONTENT_MAX_FILES))
            .collect();
        let entries = content_filter(candidates, &filters.content, limit);
        let truncated = entries.len() >= limit;
        return (entries, truncated);
    }
    let truncated = matched.len() > limit;
    let mut entries: Vec<IndexEntry> = matched.into_iter().take(limit).cloned().collect();
    if filters.content.is_empty() && !filters.terms.is_empty() && entries.len() < limit {
        let mut seen: HashSet<String> = entries.iter().map(|e| norm_key(&e.path)).collect();
        let remaining = limit - entries.len();
        let mut no_term_filters = filters.clone();
        no_term_filters.terms.clear();
        let doc_candidates: Vec<&IndexEntry> = cache
            .entries
            .iter()
            .filter(|e| {
                !e.is_dir
                    && (filters.show_hidden || !e.hidden)
                    && !seen.contains(&norm_key(&e.path))
                    && root_prefix
                        .as_ref()
                        .map(|p| norm_key(&e.path).starts_with(p))
                        .unwrap_or(true)
                    && entry_matches(e, &no_term_filters)
            })
            .take(CONTENT_MAX_FILES)
            .collect();
        for hit in content_filter(doc_candidates, &filters.terms, remaining) {
            if seen.insert(norm_key(&hit.path)) {
                entries.push(hit);
            }
        }
    }
    (entries, truncated)
}

fn live_scan(root: &Path, filters: &Filters, limit: usize) -> (Vec<IndexEntry>, bool) {
    let deadline = Instant::now() + Duration::from_secs_f32(LIVE_SCAN_BUDGET_SEC);
    let (rows, mut truncated) = scan_subtree(
        &root.to_string_lossy(),
        MAX_SCAN_ENTRIES,
        MAX_SCAN_DEPTH,
        Some(deadline),
    );
    let mut matched: Vec<IndexEntry> = rows
        .iter()
        .filter(|e| entry_matches(e, filters))
        .cloned()
        .collect();
    sort_matches(&mut matched);
    if !filters.content.is_empty() {
        let entries = content_filter(matched.iter().collect(), &filters.content, limit);
        return (entries.clone(), truncated || entries.len() >= limit);
    }
    truncated = truncated || matched.len() > limit;
    matched.truncate(limit);
    if !filters.terms.is_empty() && matched.len() < limit {
        let mut seen: HashSet<String> = matched.iter().map(|e| norm_key(&e.path)).collect();
        let remaining = limit - matched.len();
        let mut no_term_filters = filters.clone();
        no_term_filters.terms.clear();
        let doc_candidates: Vec<&IndexEntry> = rows
            .iter()
            .filter(|e| !e.is_dir && !seen.contains(&norm_key(&e.path)) && entry_matches(e, &no_term_filters))
            .take(CONTENT_MAX_FILES)
            .collect();
        for hit in content_filter(doc_candidates, &filters.terms, remaining) {
            if seen.insert(norm_key(&hit.path)) {
                matched.push(hit);
            }
        }
    }
    (matched, truncated)
}

/// Search indexed roots (or live-scan `root`) with structured filters.
pub fn search(
    raw_query: &str,
    root: Option<&str>,
    limit: usize,
    show_hidden: bool,
) -> ApiResult<Value> {
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    let mut filters = parse_query(raw_query, None);
    filters.show_hidden = show_hidden;

    let mut root_str: Option<String> = None;
    let mut root_path: Option<PathBuf> = None;
    if let Some(raw) = root.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.contains("::") || raw.to_ascii_lowercase().starts_with("nas://") {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Search inside archives or network shares is not supported",
            ));
        }
        if has_unsafe_path_component(raw) {
            return Err(err(StatusCode::BAD_REQUEST, "Invalid path"));
        }
        let path = fs_manager::validate_fs_path(raw)
            .map_err(|st| err(st, "Invalid path"))?;
        if !path.exists() || !path.is_dir() {
            return Err(err(
                StatusCode::NOT_FOUND,
                "Folder not found (it may be offline or removed)",
            ));
        }
        root_str = Some(path.to_string_lossy().to_string());
        root_path = Some(path);
    }

    if filters.raw.is_empty()
        || (filters.terms.is_empty()
            && filters.types.is_empty()
            && filters.exts.is_empty()
            && filters.sizes.is_empty()
            && filters.modified.is_empty()
            && filters.content.is_empty())
    {
        let cfg = load_config();
        return Ok(json!({
            "query": raw_query,
            "root": root_str,
            "source": if cfg.enabled { "index" } else { "scan" },
            "entries": [],
            "total": 0,
            "truncated": false,
            "filters": filters.public(),
        }));
    }

    let cfg = load_config();
    let db_ready = cache_path().exists();
    let index_ready = cfg.enabled && db_ready;
    let covered = index_ready
        && ((root_str.is_none() && !cfg.roots.is_empty())
            || root_str
                .as_deref()
                .is_some_and(|r| indexed_root_for(r, &cfg.roots).is_some()));
    if covered {
        if let Some(cache) = load_cache() {
            let (entries, truncated) = search_cache(&cache, &filters, root_str.as_deref(), limit);
            let total = entries.len();
            return Ok(json!({
                "query": raw_query,
                "root": root_str,
                "source": "index",
                "entries": entries.iter().map(IndexEntry::to_json).collect::<Vec<_>>(),
                "total": total,
                "truncated": truncated,
                "filters": filters.public(),
            }));
        }
    }
    let Some(root_path) = root_path else {
        if cfg.enabled && !db_ready {
            if !cfg.roots.is_empty() {
                start_build(cfg.roots.clone());
            }
            return Ok(json!({
                "query": raw_query,
                "root": Value::Null,
                "source": "index",
                "entries": [],
                "total": 0,
                "truncated": false,
                "indexing": true,
                "filters": filters.public(),
            }));
        }
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Provide a root folder to search, or enable the local index",
        ));
    };
    let (entries, truncated) = live_scan(&root_path, &filters, limit);
    let total = entries.len();
    Ok(json!({
        "query": raw_query,
        "root": root_str,
        "source": "scan",
        "entries": entries.iter().map(IndexEntry::to_json).collect::<Vec<_>>(),
        "total": total,
        "truncated": truncated,
        "filters": filters.public(),
    }))
}

// ---------------------------------------------------------------------------
// Incremental refresh (debounced after file mutations)
// ---------------------------------------------------------------------------

static PENDING_PATHS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static DEBOUNCE_GEN: AtomicU64 = AtomicU64::new(0);

fn pending_paths() -> &'static Mutex<HashSet<String>> {
    PENDING_PATHS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Schedule a debounced incremental refresh for changed filesystem paths.
pub fn notify_paths_changed(paths: &[String]) {
    let cfg = load_config();
    if !cfg.enabled || cfg.roots.is_empty() || !cache_path().exists() {
        return;
    }
    let mut eligible: Vec<String> = Vec::new();
    for raw in paths {
        let text = raw.trim().to_string();
        if text.is_empty() || text.contains("::") || text.to_ascii_lowercase().starts_with("nas://") {
            continue;
        }
        if indexed_root_for(&text, &cfg.roots).is_some() {
            eligible.push(text);
        }
    }
    if eligible.is_empty() {
        return;
    }
    {
        let mut pending = pending_paths().lock().unwrap_or_else(|e| e.into_inner());
        for p in eligible {
            pending.insert(p);
        }
    }
    let gen = DEBOUNCE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new()
        .name("fma-fs-index-refresh".to_string())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(INCREMENTAL_DEBOUNCE_MS));
            if DEBOUNCE_GEN.load(Ordering::SeqCst) == gen {
                flush_incremental();
            }
        });
}

/// Flush queued incremental path updates immediately (also invoked by the debounce timer).
pub fn flush_incremental() {
    let mut pending: Vec<String> = {
        let mut guard = pending_paths().lock().unwrap_or_else(|e| e.into_inner());
        let items: Vec<String> = guard.drain().collect();
        items
    };
    if pending.is_empty() {
        return;
    }
    pending.sort_by_key(|p| p.len());
    let cfg = load_config();
    if !cfg.enabled || cfg.roots.is_empty() || !cache_path().exists() {
        return;
    }
    let Some(old) = load_cache() else { return };
    let mut entries: Vec<IndexEntry> = old.entries.clone();
    for raw in pending {
        let p = Path::new(&raw);
        let path_str = p.to_string_lossy().to_string();
        let key = norm_key(&path_str);
        let prefix = path_prefix_key(&path_str);
        if p.exists() {
            let lmeta = fs::symlink_metadata(p).ok();
            let is_symlink = lmeta
                .as_ref()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if p.is_dir() && !is_symlink {
                entries.retain(|e| {
                    let ek = norm_key(&e.path);
                    ek != key && !ek.starts_with(&prefix)
                });
                let (rows, _) = scan_subtree(&path_str, MAX_SCAN_ENTRIES, MAX_SCAN_DEPTH, None);
                entries.extend(rows);
            } else {
                entries.retain(|e| norm_key(&e.path) != key);
                let meta = fs::metadata(p).ok();
                let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                entries.push(entry_from_meta(p, meta.as_ref(), is_dir));
            }
        } else {
            entries.retain(|e| {
                let ek = norm_key(&e.path);
                ek != key && !ek.starts_with(&prefix)
            });
        }
    }
    let now = epoch_ms();
    let cache = CacheFile {
        schema: INDEX_SCHEMA_VERSION.to_string(),
        last_built_ms: now,
        truncated: old.truncated,
        roots: old.roots.clone(),
        entries,
    };
    if write_cache_atomic(&cache).is_ok() {
        let count = cache.entries.len();
        let mtime = file_mtime(&cache_path()).unwrap_or_else(SystemTime::now);
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        ensure_runtime_dir(&mut rt);
        rt.loaded = Some((mtime, Arc::new(cache)));
        if !rt.building {
            rt.entry_count = count;
            rt.last_built_ms = now;
        }
    }
}

// ---------------------------------------------------------------------------
// Public status / config handlers
// ---------------------------------------------------------------------------

pub fn index_status() -> Value {
    let cfg = load_config();
    let cache = load_cache();
    let db = cache_path();
    let (building, mut error, mut entry_count, truncated, progress, elapsed_ms, last_built_ms, mut roots) = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        ensure_runtime_dir(&mut rt);
        let building = rt.building;
        let mut elapsed_ms = rt.elapsed_ms;
        if building {
            if let Some(started) = rt.started {
                elapsed_ms = started.elapsed().as_millis() as u64;
            }
        }
        let entry_count = if rt.entry_count != 0 {
            rt.entry_count
        } else if let Some(c) = &cache {
            c.entries.len()
        } else {
            rt.entry_count
        };
        (
            building,
            rt.error.clone(),
            entry_count,
            rt.truncated,
            if building { rt.progress } else { entry_count },
            elapsed_ms,
            if rt.last_built_ms != 0 {
                rt.last_built_ms
            } else {
                cache.as_ref().map(|c| c.last_built_ms).unwrap_or(0)
            },
            if building { rt.roots.clone() } else { cfg.roots.clone() },
        )
    };
    if !building && entry_count == 0 {
        if let Some(c) = &cache {
            entry_count = c.entries.len();
        }
    }
    let truncated = truncated || cache.as_ref().is_some_and(|c| c.truncated);
    let db_bytes = fs::metadata(&db).map(|m| m.len()).unwrap_or(0);
    let db_ready = db.exists();
    if !building && roots.is_empty() {
        roots = cfg.roots.clone();
    }
    if error.is_none() && !building {
        // Python keeps the previous error only while relevant; expose null otherwise.
        error = None;
    }
    json!({
        "enabled": cfg.enabled,
        "content_search": cfg.content_search,
        "roots": cfg.roots,
        "building": building,
        "progress": progress,
        "entry_count": entry_count,
        "truncated": truncated,
        "elapsed_ms": elapsed_ms,
        "last_built_ms": last_built_ms,
        "error": error,
        "db_bytes": db_bytes,
        "db_ready": db_ready,
        "indexed_roots": roots,
        "index_dir": index_dir().to_string_lossy(),
    })
}

pub fn configure_index(payload: &Value) -> ApiResult<Value> {
    let mut cfg = load_config();
    if let Some(enabled) = payload.get("enabled").and_then(Value::as_bool) {
        cfg.enabled = enabled;
    }
    if let Some(content) = payload.get("content_search").and_then(Value::as_bool) {
        cfg.content_search = content;
    }
    if let Some(roots_val) = payload.get("roots") {
        let Some(items) = roots_val.as_array() else {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "roots must be a list of folder paths",
            ));
        };
        let mut raw_roots: Vec<String> = Vec::new();
        for item in items {
            let Some(s) = item.as_str() else {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "roots must be a list of folder paths",
                ));
            };
            raw_roots.push(s.to_string());
        }
        cfg.roots = normalize_roots(&raw_roots)?;
    } else if cfg.enabled && cfg.roots.is_empty() {
        if let Ok(cwd) = std::env::current_dir() {
            if cwd.is_dir() {
                cfg.roots = normalize_roots(&[cwd.to_string_lossy().to_string()])?;
            }
        }
    }
    save_config(&cfg).map_err(|e| {
        err(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("Cannot save index config: {e}"),
        )
    })?;
    if cfg.enabled {
        start_build(cfg.roots.clone());
    }
    let status = index_status();
    let mut out = status;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("success".to_string(), json!(true));
    }
    Ok(out)
}

pub fn rebuild_index(payload: &Value) -> ApiResult<Value> {
    let mut cfg = load_config();
    if let Some(roots_val) = payload.get("roots") {
        let Some(items) = roots_val.as_array() else {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "roots must be a list of folder paths",
            ));
        };
        let mut raw_roots: Vec<String> = Vec::new();
        for item in items {
            let Some(s) = item.as_str() else {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "roots must be a list of folder paths",
                ));
            };
            raw_roots.push(s.to_string());
        }
        cfg.roots = normalize_roots(&raw_roots)?;
        cfg.enabled = true;
    }
    if cfg.roots.is_empty() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "No index roots configured",
        ));
    }
    save_config(&cfg).map_err(|e| {
        err(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("Cannot save index config: {e}"),
        )
    })?;
    let started = start_build(cfg.roots.clone());
    let mut out = index_status();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("success".to_string(), json!(true));
        obj.insert("started".to_string(), json!(started));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Axum handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct FsSearchQuery {
    pub q: Option<String>,
    pub root: Option<String>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub show_hidden: bool,
}

fn json_error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

fn api_response(result: ApiResult<Value>) -> Response {
    match result {
        Ok(v) => Json(v).into_response(),
        Err((st, msg)) => json_error(st, &msg),
    }
}

/// `GET /api/fs/search?q=...&root=...&limit=200&show_hidden=false`
pub async fn fs_search(Query(q): Query<FsSearchQuery>) -> Response {
    let raw_query = q.q.unwrap_or_default();
    let root = q.root;
    let limit = q.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    let show_hidden = q.show_hidden;
    match tokio::task::spawn_blocking(move || search(&raw_query, root.as_deref(), limit, show_hidden)).await {
        Ok(result) => api_response(result),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Search worker failed"),
    }
}

/// `GET /api/fs/index/status`
pub async fn fs_index_status(_state: State<AppState>) -> Response {
    match tokio::task::spawn_blocking(index_status).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Index worker failed"),
    }
}

fn parse_body(body: &Bytes) -> ApiResult<Value> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(body).map_err(|_| err(StatusCode::BAD_REQUEST, "Invalid JSON body"))
}

/// `POST /api/fs/index/rebuild`
pub async fn fs_index_rebuild(body: Bytes) -> Response {
    let payload = match parse_body(&body) {
        Ok(v) => v,
        Err(e) => return api_response(Err(e)),
    };
    match tokio::task::spawn_blocking(move || rebuild_index(&payload)).await {
        Ok(result) => api_response(result),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Index worker failed"),
    }
}

/// `POST /api/fs/index/config`
pub async fn fs_index_config(body: Bytes) -> Response {
    let payload = match parse_body(&body) {
        Ok(v) => v,
        Err(e) => return api_response(Err(e)),
    };
    match tokio::task::spawn_blocking(move || configure_index(&payload)).await {
        Ok(result) => api_response(result),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Index worker failed"),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use tempfile::tempdir;

    static TEST_LOCK: OnceLock<StdMutex<()>> = OnceLock::new();

    struct EnvGuard {
        prev: Option<String>,
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    fn lock_env(index_dir_override: &str) -> EnvGuard {
        let guard = TEST_LOCK
            .get_or_init(|| StdMutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("FASTMOJO_FS_INDEX_DIR").ok();
        std::env::set_var("FASTMOJO_FS_INDEX_DIR", index_dir_override);
        // Reset runtime for the new index directory.
        {
            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            *rt = Runtime::default();
        }
        {
            let mut pending = pending_paths().lock().unwrap_or_else(|e| e.into_inner());
            pending.clear();
        }
        EnvGuard { prev, _guard: guard }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => std::env::set_var("FASTMOJO_FS_INDEX_DIR", v),
                None => std::env::remove_var("FASTMOJO_FS_INDEX_DIR"),
            }
        }
    }

    fn wait_index(timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let status = index_status();
            if status["db_ready"] == true && status["building"] == false {
                return status;
            }
            if Instant::now() >= deadline {
                panic!("index did not finish: {status}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn fixture(root: &Path) -> PathBuf {
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        write_file(&data.join("report.pdf"), b"%PDF-1.4 hello");
        write_file(&data.join("movie.mkv"), &vec![b'x'; 2048]);
        write_file(&data.join("notes.txt"), b"alpha secret needle omega");
        write_file(&data.join("other.md"), b"nothing here");
        write_file(&data.join("clips").join("clip.mp4"), &vec![b'v'; 4096]);
        write_file(&data.join("clips").join("large.bin"), &vec![b'z'; 200_000]);
        let old = data.join("old.txt");
        write_file(&old, b"old file");
        // Backdate old.txt by 400 days for the modified:today filter check.
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&old) {
            let _ = file.set_modified(SystemTime::now() - Duration::from_secs(86_400 * 400));
        }
        data
    }

    #[test]
    fn parse_query_structured_filters() {
        let _env = lock_env(&std::env::temp_dir().join("fma_idx_parse_test").to_string_lossy());
        let f = parse_query(
            "type:video ext:mkv size:>100mb modified:today review \"two words\" content:needle",
            None,
        );
        assert_eq!(f.types, vec!["video".to_string()]);
        assert_eq!(f.exts, vec!["mkv".to_string()]);
        assert_eq!(f.sizes, vec![(">".to_string(), 100 * 1024 * 1024)]);
        assert_eq!(f.modified.len(), 1);
        assert_eq!(f.modified[0].0, ">=");
        assert_eq!(f.terms, vec!["review".to_string(), "two words".to_string()]);
        assert_eq!(f.content, vec!["needle".to_string()]);
        let f2 = parse_query("name:\"two words\"", None);
        assert!(f2.terms.contains(&"two words".to_string()));
    }

    #[test]
    fn live_scan_fallback_filters_and_missing_root() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let _env = lock_env(&root.join("idx").to_string_lossy());
        let data = fixture(root);
        let data_str = data.to_string_lossy().to_string();

        let r = search("report", Some(&data_str), 200, false).unwrap();
        assert_eq!(r["source"], "scan");
        let names: Vec<&str> = r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["report.pdf"]);

        let r = search("type:video", Some(&data_str), 200, false).unwrap();
        let mut names: Vec<String> = r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["clip.mp4".to_string(), "movie.mkv".to_string()]);

        let r = search("ext:mkv", Some(&data_str), 200, false).unwrap();
        assert_eq!(r["entries"][0]["name"], "movie.mkv");

        let r = search("size:>100kb", Some(&data_str), 200, false).unwrap();
        assert_eq!(r["entries"][0]["name"], "large.bin");

        let r = search("modified:today", Some(&data_str), 200, false).unwrap();
        let names: Vec<&str> = r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"report.pdf"));
        assert!(!names.contains(&"old.txt"));

        let r = search("content:needle", Some(&data_str), 200, false).unwrap();
        assert_eq!(r["entries"][0]["name"], "notes.txt");

        // Missing root -> 404; virtual and NAS roots -> 400.
        let missing = data.join("does_not_exist");
        let e = search("x", Some(&missing.to_string_lossy()), 200, false).unwrap_err();
        assert_eq!(e.0, StatusCode::NOT_FOUND);
        assert!(e.1.to_lowercase().contains("not found"));
        let e = search("x", Some(&format!("{data_str}::inner")), 200, false).unwrap_err();
        assert_eq!(e.0, StatusCode::BAD_REQUEST);
        let e = search("x", Some("nas://casaos_nas/"), 200, false).unwrap_err();
        assert_eq!(e.0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn index_config_rebuild_search_and_incremental_refresh() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let data = fixture(root);
        let data_str = data.to_string_lossy().to_string();
        let _env = lock_env(&root.join("idx").to_string_lossy());

        let status = index_status();
        assert_eq!(status["enabled"], false);

        let cfg = configure_index(&json!({
            "enabled": true,
            "roots": [data_str],
            "content_search": true,
        }))
        .unwrap();
        assert_eq!(cfg["enabled"], true);
        wait_index(Duration::from_secs(8));
        let status = index_status();
        assert_eq!(status["db_ready"], true);
        assert_eq!(status["entry_count"], 8);
        assert!(status["db_bytes"].as_u64().unwrap() > 0);

        let r = search("type:video", None, 200, false).unwrap();
        assert_eq!(r["source"], "index");
        let mut names: Vec<String> = r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["clip.mp4".to_string(), "movie.mkv".to_string()]);
        assert_eq!(r["total"], 2);

        let clips = data.join("clips").to_string_lossy().to_string();
        let r = search("type:video", Some(&clips), 200, false).unwrap();
        assert_eq!(r["entries"][0]["name"], "clip.mp4");

        let r = search("content:needle", None, 200, false).unwrap();
        assert_eq!(r["entries"][0]["name"], "notes.txt");

        // Incremental refresh after add + delete.
        let fresh = data.join("fresh_needle.txt");
        write_file(&fresh, b"fresh needle content");
        notify_paths_changed(&[fresh.to_string_lossy().to_string()]);
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut found = false;
        while Instant::now() < deadline {
            let res = search("ext:txt", Some(&data_str), 200, false).unwrap();
            if res["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == "fresh_needle.txt")
            {
                found = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(found, "incremental add was not indexed");

        fs::remove_file(&fresh).unwrap();
        notify_paths_changed(&[fresh.to_string_lossy().to_string()]);
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut remaining = true;
        while Instant::now() < deadline {
            let res = search("fresh_needle", Some(&data_str), 200, false).unwrap();
            remaining = res["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == "fresh_needle.txt");
            if !remaining {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!remaining, "incremental delete was not applied");

        let rebuilt = rebuild_index(&json!({})).unwrap();
        assert_eq!(rebuilt["success"], true);
        wait_index(Duration::from_secs(8));
        assert_eq!(index_status()["entry_count"], 8);

        // Invalid roots and no-root search errors.
        assert!(configure_index(&json!({"enabled": true, "roots": ["relative/path"]})).is_err());
        assert!(configure_index(&json!({"enabled": true, "roots": [format!("{data_str}::x")]})).is_err());
        let missing = dir.path().join("nope").to_string_lossy().to_string();
        let e = configure_index(&json!({"enabled": true, "roots": [missing]})).unwrap_err();
        assert_eq!(e.0, StatusCode::NOT_FOUND);
    }

    #[test]
    fn no_root_search_without_index_errors() {
        let dir = tempdir().unwrap();
        let _env = lock_env(&dir.path().join("idx_noroot").to_string_lossy());
        let e = search("anything", None, 200, false).unwrap_err();
        assert_eq!(e.0, StatusCode::BAD_REQUEST);
    }
}
