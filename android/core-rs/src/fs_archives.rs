//! Virtual archive browsing and safe extraction matching `backend/services/fs_archives.py`.
//!
//! Archives are addressed via virtual paths `<absolute archive path>::<inner posix path>`.
//! ZIP and TAR (plus gzip/bzip2/xz compressed tar) are read natively with the `zip`/`tar`
//! crates; 7Z and RAR fall back to the system bsdtar/7z executable when available. Every
//! archive member path is validated against traversal/absolute-path escapes before listing,
//! previewing or extracting.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::fs_manager::{self, MAX_LIST_LIMIT};

const MAX_EXTRACT_ENTRIES: usize = 10_000;
const MAX_EXTRACT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_ARCHIVE_PREVIEW_BYTES: usize = 256 * 1024 * 1024;
const MAX_XZ_TAR_BYTES: u64 = 512 * 1024 * 1024;
const EXTERNAL_TIMEOUT_SEC: Duration = Duration::from_secs(10);

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

type ApiResult<T> = Result<T, (StatusCode, String)>;

fn err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, String) {
    (status, msg.into())
}

pub fn is_archive_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.ends_with(".zip")
        || low.ends_with(".7z")
        || low.ends_with(".rar")
        || low.ends_with(".tar")
        || low.ends_with(".tar.gz")
        || low.ends_with(".tgz")
        || low.ends_with(".tar.bz2")
        || low.ends_with(".tbz2")
        || low.ends_with(".tar.xz")
        || low.ends_with(".txz")
}

pub fn is_virtual_path(raw: &str) -> bool {
    raw.contains("::")
}

fn archive_kind(archive: &Path) -> &'static str {
    let low = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if low.ends_with(".zip") {
        "zip"
    } else if low.ends_with(".7z") {
        "7z"
    } else if low.ends_with(".rar") {
        "rar"
    } else if low.ends_with(".tar")
        || low.ends_with(".tar.gz")
        || low.ends_with(".tgz")
        || low.ends_with(".tar.bz2")
        || low.ends_with(".tbz2")
        || low.ends_with(".tar.xz")
        || low.ends_with(".txz")
    {
        "tar"
    } else {
        "unknown"
    }
}

fn normalize_inner(raw: &str) -> ApiResult<String> {
    if raw.contains('\0') {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid archive path"));
    }
    let text = raw.replace('\\', "/");
    let mut segs: Vec<&str> = Vec::new();
    for seg in text.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Invalid path traversal in archive path",
            ));
        }
        segs.push(seg);
    }
    Ok(segs.join("/"))
}

/// Normalizes a member path from an archive; returns `None` for unsafe entries.
fn normalize_member_name(raw: &str) -> Option<(String, bool)> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let text = raw.replace('\\', "/");
    let dir_hint = text.ends_with('/');
    if text.starts_with('/') {
        return None;
    }
    let mut segs: Vec<&str> = Vec::new();
    for seg in text.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return None;
        }
        let seg_bytes = seg.as_bytes();
        if segs.is_empty()
            && seg_bytes.len() == 2
            && seg_bytes[1] == b':'
            && seg_bytes[0].is_ascii_alphabetic()
        {
            return None;
        }
        if seg.contains(':') {
            return None;
        }
        segs.push(seg);
    }
    if segs.is_empty() {
        return None;
    }
    Some((segs.join("/"), dir_hint))
}

fn parse_archive_virtual(raw: &str) -> ApiResult<(PathBuf, String)> {
    if raw.contains('\0') {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid path"));
    }
    let text = raw.trim();
    let (archive_raw, inner_raw) = match text.split_once("::") {
        Some((a, i)) => {
            if i.contains("::") {
                return Err(err(StatusCode::BAD_REQUEST, "Invalid archive path"));
            }
            (a, i)
        }
        None => (text, ""),
    };
    let archive = fs_manager::validate_fs_path(archive_raw)
        .map_err(|st| err(st, "Invalid path"))?;
    if !archive.is_file() {
        return Err(err(StatusCode::NOT_FOUND, "Archive not found"));
    }
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !is_archive_name(&name) {
        return Err(err(StatusCode::BAD_REQUEST, "Unsupported archive format"));
    }
    let inner = normalize_inner(inner_raw)?;
    Ok((archive, inner))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Converts a civil date to epoch milliseconds (UTC). Mirrors enough of Python's `mktime` parity
/// for sorting/date filters without pulling in a timezone crate.
fn civil_to_epoch_ms(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> u64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + hour as i64 * 3600 + min as i64 * 60 + sec as i64;
    if secs < 0 {
        0
    } else {
        secs as u64 * 1000
    }
}

#[derive(Clone, Debug)]
struct Member {
    name: String,
    is_dir: bool,
    size: u64,
    modified_ms: u64,
}

// ---------------------------------------------------------------------------
// Native ZIP / TAR readers
// ---------------------------------------------------------------------------

fn zip_members(archive: &Path) -> ApiResult<Vec<Member>> {
    let file = File::open(archive).map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read archive: {e}")))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read ZIP archive: {e}")))?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let entry = match zip.by_index_raw(i) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let Some((name, dir_hint)) = normalize_member_name(entry.name()) else {
            continue;
        };
        let is_dir = dir_hint || entry.is_dir();
        let modified_ms = entry
            .last_modified()
            .map(|dt| {
                civil_to_epoch_ms(
                    dt.year() as i32,
                    dt.month() as u32,
                    dt.day() as u32,
                    dt.hour() as u32,
                    dt.minute() as u32,
                    dt.second() as u32,
                )
            })
            .unwrap_or(0);
        out.push(Member {
            name,
            is_dir,
            size: if is_dir { 0 } else { entry.size() },
            modified_ms,
        });
    }
    Ok(out)
}

struct LimitedVecWriter {
    buf: Vec<u8>,
    cap: u64,
    exceeded: bool,
}

impl Write for LimitedVecWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buf.len() as u64 + data.len() as u64 > self.cap {
            self.exceeded = true;
            return Err(io::Error::new(io::ErrorKind::Other, "archive decompressed size limit exceeded"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum TarReader {
    Plain(File),
    Gz(flate2::read::GzDecoder<File>),
    Bz(bzip2::read::BzDecoder<File>),
    Memory(Cursor<Vec<u8>>),
}

impl Read for TarReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            TarReader::Plain(f) => f.read(buf),
            TarReader::Gz(f) => f.read(buf),
            TarReader::Bz(f) => f.read(buf),
            TarReader::Memory(c) => c.read(buf),
        }
    }
}

fn open_tar(archive: &Path) -> ApiResult<tar::Archive<TarReader>> {
    let low = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let file = File::open(archive).map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read archive: {e}")))?;
    let reader = if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
        TarReader::Gz(flate2::read::GzDecoder::new(file))
    } else if low.ends_with(".tar.bz2") || low.ends_with(".tbz2") {
        TarReader::Bz(bzip2::read::BzDecoder::new(file))
    } else if low.ends_with(".tar.xz") || low.ends_with(".txz") {
        let mut input = io::BufReader::new(file);
        let mut writer = LimitedVecWriter {
            buf: Vec::new(),
            cap: MAX_XZ_TAR_BYTES,
            exceeded: false,
        };
        if let Err(e) = lzma_rs::xz_decompress(&mut input, &mut writer) {
            if writer.exceeded {
                return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive extraction limit exceeded"));
            }
            return Err(err(StatusCode::BAD_REQUEST, format!("Cannot read TAR archive: {e}")));
        }
        TarReader::Memory(Cursor::new(writer.buf))
    } else {
        TarReader::Plain(file)
    };
    Ok(tar::Archive::new(reader))
}

fn tar_members(archive: &Path) -> ApiResult<Vec<Member>> {
    let mut tf = open_tar(archive)?;
    let entries = tf
        .entries()
        .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read TAR archive: {e}")))?;
    let mut out = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let Ok(path) = entry.path() else { continue };
        let raw = path.to_string_lossy().replace('\\', "/");
        let Some((name, _hint)) = normalize_member_name(&raw) else {
            continue;
        };
        let etype = entry.header().entry_type();
        let is_dir = etype.is_dir();
        let size = if is_dir || etype.is_symlink() {
            0
        } else {
            entry.header().size().unwrap_or(0)
        };
        let modified_ms = entry
            .header()
            .mtime()
            .map(|s| s.saturating_mul(1000))
            .unwrap_or(0);
        out.push(Member {
            name,
            is_dir,
            size,
            modified_ms,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// External bsdtar/7z fallback (7Z / RAR)
// ---------------------------------------------------------------------------

fn find_external_tool() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["tar.exe", "bsdtar.exe", "7z.exe", "7za.exe", "tar", "bsdtar", "7z", "7za"]
    } else {
        &["bsdtar", "tar", "7z", "7za"]
    };
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

struct ToolOutput {
    status_ok: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    timed_out: bool,
}

fn command_with_hidden_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn run_tool(args: &[String], timeout: Duration) -> Result<ToolOutput, String> {
    let tool = find_external_tool().ok_or_else(|| "Archive tool unavailable".to_string())?;
    let mut cmd = Command::new(&tool);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command_with_hidden_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("Cannot run external archive tool: {e}"))?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stdout_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stderr_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break None,
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(ToolOutput {
        status_ok: status.map(|s| s.success()).unwrap_or(false),
        stdout,
        stderr,
        timed_out,
    })
}

fn parse_bsdtar_verbose(text: &str) -> Option<Vec<Member>> {
    let mut members = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        // First 8 whitespace-separated fields then the remaining name (may contain spaces).
        let mut fields: Vec<&str> = Vec::with_capacity(9);
        let mut rest = line.trim_start();
        for _ in 0..8 {
            if rest.is_empty() {
                return None;
            }
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            fields.push(&rest[..end]);
            rest = rest[end..].trim_start();
        }
        if rest.is_empty() {
            return None;
        }
        fields.push(rest);
        let mode = fields[0];
        let size = fields[4].parse::<u64>().unwrap_or(0);
        let parsed = normalize_member_name(fields[8])?;
        let (name, _dir_hint) = parsed;
        let is_dir = mode.starts_with('d') || (!mode.starts_with('l') && fields[8].ends_with('/'));
        let modified_ms = {
            let month = match fields[5].to_ascii_lowercase().get(..3).unwrap_or("") {
                "jan" => 1,
                "feb" => 2,
                "mar" => 3,
                "apr" => 4,
                "may" => 5,
                "jun" => 6,
                "jul" => 7,
                "aug" => 8,
                "sep" => 9,
                "oct" => 10,
                "nov" => 11,
                "dec" => 12,
                _ => 0,
            };
            let day = fields[6].parse::<u32>().unwrap_or(0);
            if month > 0 && day > 0 {
                if let Some((h, m)) = fields[7].split_once(':') {
                    let year = 1970 + ((now_ms() / 1000) / 31_556_952) as i32;
                    civil_to_epoch_ms(
                        year,
                        month,
                        day,
                        h.parse().unwrap_or(0),
                        m.parse().unwrap_or(0),
                        0,
                    )
                } else {
                    civil_to_epoch_ms(
                        fields[7].parse::<i32>().unwrap_or(1970),
                        month,
                        day,
                        0,
                        0,
                        0,
                    )
                }
            } else {
                0
            }
        };
        members.push(Member {
            name,
            is_dir,
            size: if is_dir { 0 } else { size },
            modified_ms,
        });
    }
    Some(members)
}

fn external_members(archive: &Path) -> ApiResult<Vec<Member>> {
    if find_external_tool().is_none() {
        return Err(err(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "7Z and RAR archives require the system tar (bsdtar) or 7z executable",
        ));
    }
    let args = vec!["-tvf".to_string(), archive.to_string_lossy().to_string()];
    let out = run_tool(&args, EXTERNAL_TIMEOUT_SEC).map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, e))?;
    if out.timed_out {
        return Err(err(StatusCode::GATEWAY_TIMEOUT, "Archive listing timed out"));
    }
    if !out.status_ok {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(err(
            StatusCode::BAD_REQUEST,
            format!("Cannot read archive: {}", if stderr.is_empty() { "invalid archive".to_string() } else { stderr }),
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if let Some(parsed) = parse_bsdtar_verbose(&text) {
        return Ok(parsed);
    }
    // Fallback to name-only listing.
    let args = vec!["-tf".to_string(), archive.to_string_lossy().to_string()];
    let out2 = run_tool(&args, EXTERNAL_TIMEOUT_SEC).map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, e))?;
    if out2.timed_out {
        return Err(err(StatusCode::GATEWAY_TIMEOUT, "Archive listing timed out"));
    }
    if !out2.status_ok {
        let stderr = String::from_utf8_lossy(&out2.stderr).trim().to_string();
        return Err(err(
            StatusCode::BAD_REQUEST,
            format!("Cannot read archive: {}", if stderr.is_empty() { "invalid archive".to_string() } else { stderr }),
        ));
    }
    let mut members = Vec::new();
    for line in String::from_utf8_lossy(&out2.stdout).lines() {
        if let Some((name, hint)) = normalize_member_name(line.trim()) {
            members.push(Member {
                name,
                is_dir: hint,
                size: 0,
                modified_ms: 0,
            });
        }
    }
    Ok(members)
}

fn list_members(archive: &Path) -> ApiResult<Vec<Member>> {
    match archive_kind(archive) {
        "zip" => zip_members(archive),
        "tar" => tar_members(archive),
        _ => external_members(archive),
    }
}

// ---------------------------------------------------------------------------
// Entries / listing
// ---------------------------------------------------------------------------

fn mime_for_name(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "inode/directory".to_string();
    }
    fs_manager::mime_for(Path::new(name), false).to_string()
}

fn entry_dict(
    path_str: &str,
    name: &str,
    is_dir: bool,
    size: u64,
    modified_ms: u64,
) -> Value {
    let ext = if is_dir {
        String::new()
    } else {
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    json!({
        "id": path_str,
        "path": path_str,
        "name": name,
        "is_dir": is_dir,
        "is_symlink": false,
        "size": if is_dir { 0 } else { size },
        "child_count": 0,
        "modified_ms": modified_ms,
        "created_ms": modified_ms,
        "ext": ext,
        "kind": fs_manager::entry_kind(name, is_dir),
        "mime": mime_for_name(name, is_dir),
        "hidden": name.starts_with('.'),
        "readonly": true,
    })
}

#[derive(Clone)]
struct Child {
    is_dir: bool,
    size: u64,
    modified_ms: u64,
}

fn children_map(members: &[Member], inner: &str) -> HashMap<String, Child> {
    let inner_segs: Vec<&str> = if inner.is_empty() {
        Vec::new()
    } else {
        inner.split('/').collect()
    };
    let mut children: HashMap<String, Child> = HashMap::new();
    for member in members {
        let segs: Vec<&str> = member.name.split('/').collect();
        if segs.len() <= inner_segs.len() {
            continue;
        }
        if !inner_segs.is_empty() && segs[..inner_segs.len()] != inner_segs[..] {
            continue;
        }
        let rest = &segs[inner_segs.len()..];
        if rest.is_empty() {
            continue;
        }
        let name = rest[0].to_string();
        let is_dir = rest.len() > 1 || member.is_dir;
        if let Some(existing) = children.get(&name) {
            if existing.is_dir && !is_dir {
                continue;
            }
            if !existing.is_dir && is_dir {
                children.insert(
                    name,
                    Child {
                        is_dir: true,
                        size: 0,
                        modified_ms: member.modified_ms,
                    },
                );
            }
            continue;
        }
        children.insert(
            name,
            Child {
                is_dir,
                size: if is_dir { 0 } else { member.size },
                modified_ms: member.modified_ms,
            },
        );
    }
    children
}

pub fn list_archive(
    raw_path: &str,
    sort: &str,
    order: &str,
    show_hidden: bool,
    cursor: Option<&str>,
    limit: usize,
) -> ApiResult<Value> {
    let (archive, inner) = parse_archive_virtual(raw_path)?;
    let offset = match cursor {
        Some(c) if !c.trim().is_empty() => c
            .trim()
            .parse::<usize>()
            .map_err(|_| err(StatusCode::BAD_REQUEST, "Invalid cursor"))?,
        _ => 0,
    };
    let limit = limit.clamp(1, MAX_LIST_LIMIT);
    let members = list_members(&archive)?;
    let children = children_map(&members, &inner);
    let archive_root = format!("{}::", archive.to_string_lossy());
    let mut entries: Vec<Value> = Vec::new();
    for (name, item) in children {
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let child_inner = if inner.is_empty() {
            name.clone()
        } else {
            format!("{inner}/{name}")
        };
        let mut entry = entry_dict(
            &format!("{archive_root}{child_inner}"),
            &name,
            item.is_dir,
            item.size,
            item.modified_ms,
        );
        if item.is_dir {
            let count = children_map(&members, &child_inner).len();
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("child_count".to_string(), json!(count));
            }
        }
        entries.push(entry);
    }
    let sort_key = sort.to_ascii_lowercase();
    let descending = order.eq_ignore_ascii_case("desc");
    let key_fn = |e: &Value| -> (String, String, u64) {
        let name = e["name"].as_str().unwrap_or("").to_ascii_lowercase();
        let ext = e["ext"].as_str().unwrap_or("").to_ascii_lowercase();
        let size = e["size"].as_u64().unwrap_or(0);
        let modified = e["modified_ms"].as_u64().unwrap_or(0);
        match sort_key.as_str() {
            "size" => (format!("{size:020}"), name.clone(), 0),
            "modified" => (format!("{modified:020}"), name.clone(), 0),
            "type" | "kind" => (format!("{ext}\0{name}"), String::new(), 0),
            _ => (name, String::new(), 0),
        }
    };
    let mut folders: Vec<Value> = entries.iter().filter(|e| e["is_dir"] == true).cloned().collect();
    let mut files: Vec<Value> = entries.iter().filter(|e| e["is_dir"] != true).cloned().collect();
    folders.sort_by_key(key_fn);
    files.sort_by_key(key_fn);
    if descending {
        folders.reverse();
        files.reverse();
    }
    folders.extend(files);
    let total = folders.len();
    let page: Vec<Value> = folders.into_iter().skip(offset).take(limit).collect();
    let next_cursor = if offset + limit < total {
        Value::String((offset + limit).to_string())
    } else {
        Value::Null
    };
    let (current_path, parent) = if !inner.is_empty() {
        let parent_inner = inner.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let parent = if parent_inner.is_empty() {
            archive_root.clone()
        } else {
            format!("{archive_root}{parent_inner}")
        };
        (format!("{archive_root}{inner}"), Some(parent))
    } else {
        let parent = archive
            .parent()
            .filter(|p| *p != archive.as_path())
            .map(|p| p.to_string_lossy().to_string());
        (archive_root.clone(), parent)
    };
    Ok(json!({
        "path": current_path,
        "parent": parent,
        "entries": page,
        "total": total,
        "next_cursor": next_cursor,
        "sort": if sort_key.is_empty() { "name".to_string() } else { sort_key },
        "order": if descending { "desc" } else { "asc" },
        "archive": true,
    }))
}

pub fn stat_archive_entry(raw_path: &str, recursive: bool) -> ApiResult<Value> {
    let (archive, inner) = parse_archive_virtual(raw_path)?;
    if inner.is_empty() {
        let mut entry = fs_manager::stat_path_sync(&archive.to_string_lossy(), false)
            .map_err(|(st, msg)| (st, msg))?;
        let virtual_path = format!("{}::", archive.to_string_lossy());
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("id".to_string(), json!(virtual_path));
            obj.insert("path".to_string(), json!(virtual_path));
            obj.insert("is_dir".to_string(), json!(true));
            obj.insert("is_virtual".to_string(), json!(true));
            obj.insert("archive".to_string(), json!(true));
            obj.insert("kind".to_string(), json!("folder"));
        }
        return Ok(entry);
    }
    let members = list_members(&archive)?;
    let parent_inner = inner.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    let name = inner.rsplit('/').next().unwrap_or("");
    let children = children_map(&members, parent_inner);
    let Some(item) = children.get(name) else {
        return Err(err(StatusCode::NOT_FOUND, "Archive entry not found"));
    };
    let child_inner = if parent_inner.is_empty() {
        name.to_string()
    } else {
        format!("{parent_inner}/{name}")
    };
    let virtual_path = format!("{}::{child_inner}", archive.to_string_lossy());
    let mut entry = entry_dict(
        &virtual_path,
        name,
        item.is_dir,
        item.size,
        item.modified_ms,
    );
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("is_virtual".to_string(), json!(true));
        obj.insert("archive".to_string(), json!(true));
        obj.insert("accessed_ms".to_string(), json!(item.modified_ms));
        obj.insert("child_count".to_string(), json!(0));
        obj.insert("recursive_size".to_string(), json!(false));
        if item.is_dir && recursive {
            let prefix = format!("{child_inner}/");
            let total: u64 = members
                .iter()
                .filter(|m| m.name == child_inner || m.name.starts_with(&prefix))
                .filter(|m| !m.is_dir)
                .map(|m| m.size)
                .sum();
            obj.insert("child_count".to_string(), json!(children.len()));
            obj.insert("size".to_string(), json!(total));
            obj.insert("recursive_size".to_string(), json!(true));
        }
    }
    Ok(entry)
}

// ---------------------------------------------------------------------------
// Archive member preview (Quick Look)
// ---------------------------------------------------------------------------

pub fn read_archive_entry_bytes(raw_path: &str, max_bytes: usize) -> ApiResult<(Vec<u8>, String)> {
    let (archive, inner) = parse_archive_virtual(raw_path)?;
    if inner.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Path is inside an archive"));
    }
    let members = list_members(&archive)?;
    let target = members
        .iter()
        .find(|m| m.name == inner)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Archive entry not found"))?;
    if target.is_dir {
        return Err(err(StatusCode::BAD_REQUEST, "Archive entry is a directory"));
    }
    if target.size > max_bytes as u64 {
        return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive entry is too large to preview"));
    }
    let mut data: Vec<u8> = Vec::new();
    match archive_kind(&archive) {
        "zip" => {
            let file = File::open(&archive).map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read archive: {e}")))?;
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read ZIP archive: {e}")))?;
            let mut found = None;
            for i in 0..zip.len() {
                let Ok(entry) = zip.by_index_raw(i) else { continue };
                if let Some((name, _)) = normalize_member_name(entry.name()) {
                    if name == inner {
                        found = Some(i);
                        break;
                    }
                }
            }
            let Some(idx) = found else {
                return Err(err(StatusCode::NOT_FOUND, "Archive entry not found"));
            };
            let entry = zip
                .by_index(idx)
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read archive entry: {e}")))?;
            entry
                .take(max_bytes as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read archive entry: {e}")))?;
        }
        "tar" => {
            let mut tf = open_tar(&archive)?;
            let entries = tf
                .entries()
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read TAR archive: {e}")))?;
            let mut reader: Option<tar::Entry<'_, TarReader>> = None;
            for entry in entries {
                let Ok(entry) = entry else { continue };
                let Ok(path) = entry.path() else { continue };
                let raw = path.to_string_lossy().replace('\\', "/");
                if let Some((name, _)) = normalize_member_name(&raw) {
                    if name == inner {
                        reader = Some(entry);
                        break;
                    }
                }
            }
            let Some(entry) = reader else {
                return Err(err(StatusCode::NOT_FOUND, "Archive entry not found"));
            };
            if !entry.header().entry_type().is_file() {
                return Err(err(StatusCode::NOT_FOUND, "Archive entry not found"));
            }
            entry
                .take(max_bytes as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read archive entry: {e}")))?;
        }
        _ => {
            if find_external_tool().is_none() {
                return Err(err(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Archive preview requires bsdtar or 7z",
                ));
            }
            let args = vec![
                "-xOf".to_string(),
                archive.to_string_lossy().to_string(),
                inner.clone(),
            ];
            let out = run_tool(&args, EXTERNAL_TIMEOUT_SEC)
                .map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, e))?;
            if out.timed_out {
                return Err(err(StatusCode::GATEWAY_TIMEOUT, "Archive read timed out"));
            }
            if !out.status_ok {
                return Err(err(StatusCode::BAD_REQUEST, "Cannot read archive entry"));
            }
            data = out.stdout;
            if data.len() > max_bytes {
                data.truncate(max_bytes);
            }
        }
    }
    if data.len() > max_bytes {
        data.truncate(max_bytes);
    }
    let mime = mime_for_name(&inner, false);
    Ok((data, mime))
}

/// Bounded UTF-8 text preview for an archive member (Quick Look).
pub fn read_archive_text_preview(raw_path: &str, max_bytes: usize) -> ApiResult<Value> {
    let max_bytes = max_bytes.clamp(1024, 2_000_000);
    let (data, mime) = read_archive_entry_bytes(raw_path, max_bytes)?;
    let head = &data[..data.len().min(max_bytes)];
    let binary = head.iter().take(4096).any(|b| *b == 0);
    let content = if binary {
        String::new()
    } else {
        String::from_utf8_lossy(head)
            .trim_start_matches('\u{feff}')
            .to_string()
    };
    let inner_name = raw_path
        .split_once("::")
        .map(|(_, r)| r.trim_end_matches('/').rsplit('/').next().unwrap_or(""))
        .unwrap_or("");
    Ok(json!({
        "path": raw_path,
        "name": inner_name,
        "size": data.len(),
        "truncated": data.len() >= max_bytes,
        "binary": binary,
        "content": content,
        "mime": mime,
    }))
}

// ---------------------------------------------------------------------------
// Safe extraction
// ---------------------------------------------------------------------------

fn unique_target(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let suffix = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..10_000 {
        let candidate = parent.join(format!("{stem} ({n}){suffix}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem} (copy){suffix}"))
}

fn selection_includes(name: &str, selected: &[String]) -> bool {
    if selected.is_empty() {
        return true;
    }
    selected
        .iter()
        .any(|sel| name == sel || name.starts_with(&format!("{sel}/")))
}

fn normalize_extract_selection(entries: Option<Vec<String>>, base_inner: &str) -> ApiResult<Vec<String>> {
    let mut selected: Vec<String> = Vec::new();
    for raw in entries.unwrap_or_default() {
        let text = raw.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let inner_part = if let Some((_, right)) = text.split_once("::") {
            right
        } else {
            text.as_str()
        };
        let norm = normalize_inner(inner_part)?;
        if !norm.is_empty() && !selected.contains(&norm) {
            selected.push(norm);
        }
    }
    if selected.is_empty() && !base_inner.is_empty() {
        selected.push(base_inner.to_string());
    }
    Ok(selected)
}

fn cleanup_dir(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

pub fn extract_archive(
    raw_path: &str,
    dest_raw: &str,
    entries: Option<Vec<String>>,
) -> ApiResult<Value> {
    let (archive, base_inner) = parse_archive_virtual(raw_path)?;
    let dest = fs_manager::validate_fs_path(dest_raw)
        .map_err(|st| err(st, "Invalid path"))?;
    if !dest.is_dir() {
        return Err(err(StatusCode::NOT_FOUND, "Destination folder not found"));
    }
    let selected = normalize_extract_selection(entries, &base_inner)?;
    let mut count = 0usize;
    let mut skipped = 0usize;
    let mut total_bytes: u64 = 0;

    match archive_kind(&archive) {
        "zip" => {
            let file = File::open(&archive).map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, format!("Cannot read archive: {e}")))?;
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read ZIP archive: {e}")))?;
            for i in 0..zip.len() {
                let Some((name, hint)) = (match zip.by_index_raw(i) {
                    Ok(e) => normalize_member_name(e.name()),
                    Err(_) => None,
                }) else {
                    skipped += 1;
                    continue;
                };
                let (is_dir, is_symlink, declared_size) = match zip.by_index_raw(i) {
                    Ok(e) => (
                        hint || e.is_dir(),
                        e.unix_mode().map(|m| (m & 0o170000) == 0o120000).unwrap_or(false),
                        e.size(),
                    ),
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                };
                if is_symlink {
                    skipped += 1;
                    continue;
                }
                if !selection_includes(&name, &selected) {
                    continue;
                }
                let mut target = dest.clone();
                for seg in name.split('/') {
                    target.push(seg);
                }
                if is_dir {
                    let _ = fs::create_dir_all(&target);
                    continue;
                }
                if count >= MAX_EXTRACT_ENTRIES || total_bytes.saturating_add(declared_size) > MAX_EXTRACT_BYTES {
                    return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive extraction limit exceeded"));
                }
                if let Some(parent) = target.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let target = unique_target(&target);
                let entry = zip
                    .by_index(i)
                    .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read archive entry: {e}")))?;
                let mut out = File::create(&target)
                    .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Extraction failed: {e}")))?;
                let remaining = MAX_EXTRACT_BYTES.saturating_sub(total_bytes);
                let written = io::copy(&mut entry.take(remaining + 1), &mut out)
                    .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Extraction failed: {e}")))?;
                if written > remaining {
                    let _ = fs::remove_file(&target);
                    return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive extraction limit exceeded"));
                }
                count += 1;
                total_bytes = total_bytes.saturating_add(written);
            }
        }
        "tar" => {
            let mut tf = open_tar(&archive)?;
            let entries_iter = tf
                .entries()
                .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Cannot read TAR archive: {e}")))?;
            for entry in entries_iter {
                let entry = match entry {
                    Ok(e) => e,
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                };
                let raw = match entry.path() {
                    Ok(p) => p.to_string_lossy().replace('\\', "/"),
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                };
                let Some((name, _hint)) = normalize_member_name(&raw) else {
                    skipped += 1;
                    continue;
                };
                if !selection_includes(&name, &selected) {
                    continue;
                }
                let etype = entry.header().entry_type();
                let mut target = dest.clone();
                for seg in name.split('/') {
                    target.push(seg);
                }
                if etype.is_dir() {
                    let _ = fs::create_dir_all(&target);
                    continue;
                }
                if !etype.is_file() {
                    skipped += 1;
                    continue;
                }
                let size = entry.header().size().unwrap_or(0);
                if count >= MAX_EXTRACT_ENTRIES || total_bytes.saturating_add(size) > MAX_EXTRACT_BYTES {
                    return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive extraction limit exceeded"));
                }
                if let Some(parent) = target.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let target = unique_target(&target);
                let mut out = File::create(&target)
                    .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Extraction failed: {e}")))?;
                let remaining = MAX_EXTRACT_BYTES.saturating_sub(total_bytes);
                let written = io::copy(&mut entry.take(remaining + 1), &mut out)
                    .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Extraction failed: {e}")))?;
                if written > remaining {
                    let _ = fs::remove_file(&target);
                    return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive extraction limit exceeded"));
                }
                count += 1;
                total_bytes = total_bytes.saturating_add(written);
            }
        }
        _ => {
            if find_external_tool().is_none() {
                return Err(err(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "7Z and RAR extraction requires bsdtar or 7z",
                ));
            }
            let tmp_dir = std::env::temp_dir().join(format!(
                "fma_archive_extract_{}_{}",
                std::process::id(),
                TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&tmp_dir)
                .map_err(|e| err(StatusCode::SERVICE_UNAVAILABLE, format!("Cannot create temp dir: {e}")))?;
            let args = vec![
                "-xf".to_string(),
                archive.to_string_lossy().to_string(),
                "-C".to_string(),
                tmp_dir.to_string_lossy().to_string(),
            ];
            let out = match run_tool(&args, EXTERNAL_TIMEOUT_SEC) {
                Ok(o) => o,
                Err(e) => {
                    cleanup_dir(&tmp_dir);
                    return Err(err(StatusCode::SERVICE_UNAVAILABLE, e));
                }
            };
            if out.timed_out {
                cleanup_dir(&tmp_dir);
                return Err(err(StatusCode::GATEWAY_TIMEOUT, "Archive extraction timed out"));
            }
            if !out.status_ok {
                cleanup_dir(&tmp_dir);
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    format!("Cannot extract archive: {}", if stderr.is_empty() { "invalid archive".to_string() } else { stderr }),
                ));
            }
            let result = copy_external_tree(&tmp_dir, &tmp_dir, &dest, &selected, &mut count, &mut skipped, &mut total_bytes);
            cleanup_dir(&tmp_dir);
            result?;
        }
    }
    Ok(json!({
        "success": true,
        "count": count,
        "skipped": skipped,
        "dest": dest.to_string_lossy(),
        "archive": archive.to_string_lossy(),
    }))
}

fn copy_external_tree(
    root: &Path,
    current: &Path,
    dest: &Path,
    selected: &[String],
    count: &mut usize,
    skipped: &mut usize,
    total_bytes: &mut u64,
) -> ApiResult<()> {
    let rd = match fs::read_dir(current) {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };
    for item in rd.flatten() {
        let path = item.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            *skipped += 1;
            continue;
        }
        if meta.is_dir() {
            copy_external_tree(root, &path, dest, selected, count, skipped, total_bytes)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let rel = match path.strip_prefix(root) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        if !selection_includes(&rel, selected) {
            continue;
        }
        if *count >= MAX_EXTRACT_ENTRIES
            || total_bytes.saturating_add(meta.len()) > MAX_EXTRACT_BYTES
        {
            return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Archive extraction limit exceeded"));
        }
        let mut target = dest.to_path_buf();
        for seg in rel.split('/') {
            target.push(seg);
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let target = unique_target(&target);
        fs::copy(&path, &target)
            .map_err(|e| err(StatusCode::BAD_REQUEST, format!("Extraction failed: {e}")))?;
        *count += 1;
        *total_bytes = total_bytes.saturating_add(meta.len());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Axum handler
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ArchiveExtractReq {
    pub path: String,
    pub dest: String,
    #[serde(default)]
    pub entries: Option<Vec<String>>,
}

/// `POST /api/fs/archive/extract`
pub async fn fs_archive_extract(Json(req): Json<ArchiveExtractReq>) -> Response {
    match tokio::task::spawn_blocking(move || extract_archive(&req.path, &req.dest, req.entries)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((st, msg))) => (st, Json(json!({ "detail": msg }))).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Filesystem worker failed" })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    #[test]
    fn zip_browse_raw_extract_and_rejects_traversal() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let zip_path = root.join("bundle.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("clips/a.txt", opts).unwrap();
            zw.write_all(b"alpha").unwrap();
            zw.start_file("notes.txt", opts).unwrap();
            zw.write_all(b"hello zip").unwrap();
            zw.start_file("../evil.txt", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let virt = format!("{}::", zip_path.to_string_lossy());
        let listed = list_archive(&virt, "name", "asc", false, None, 500).unwrap();
        let names: Vec<String> = listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names[0], "clips");
        assert!(names.contains(&"notes.txt".to_string()));
        assert!(!names.iter().any(|n| n.contains("evil")));

        let nested = list_archive(
            &format!("{}::clips", zip_path.to_string_lossy()),
            "name",
            "asc",
            false,
            None,
            500,
        )
        .unwrap();
        assert_eq!(nested["parent"], virt);
        assert_eq!(nested["entries"][0]["name"], "a.txt");

        let (bytes, _mime) = read_archive_entry_bytes(
            &format!("{}::notes.txt", zip_path.to_string_lossy()),
            1024,
        )
        .unwrap();
        assert_eq!(bytes, b"hello zip");

        let dirty = format!("{}::../x", zip_path.to_string_lossy());
        assert!(list_archive(&dirty, "name", "asc", false, None, 500).is_err());

        let dest = root.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let out = extract_archive(&virt, &dest.to_string_lossy(), None).unwrap();
        assert_eq!(out["success"], true);
        assert_eq!(fs::read(dest.join("clips").join("a.txt")).unwrap(), b"alpha");
        assert!(!root.join("evil.txt").exists());

        // Re-extract does not overwrite, creates a unique name.
        extract_archive(&virt, &dest.to_string_lossy(), None).unwrap();
        assert!(dest.join("notes (1).txt").exists());
    }

    #[test]
    fn tar_gz_browse_preview_and_extract() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let tar_path = root.join("bundle.tar.gz");
        {
            let file = File::create(&tar_path).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);
            let data = b"hello tar";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(1_700_000_000);
            header.set_cksum();
            builder.append_data(&mut header, "folder/inner.txt", &data[..]).unwrap();
            builder.finish().unwrap();
        }
        let virt = format!("{}::", tar_path.to_string_lossy());
        let listed = list_archive(&virt, "name", "asc", false, None, 500).unwrap();
        assert_eq!(listed["entries"][0]["name"], "folder");
        let sub = list_archive(
            &format!("{}::folder", tar_path.to_string_lossy()),
            "name",
            "asc",
            false,
            None,
            500,
        )
        .unwrap();
        assert_eq!(sub["entries"][0]["name"], "inner.txt");
        let (bytes, _) = read_archive_entry_bytes(
            &format!("{}::folder/inner.txt", tar_path.to_string_lossy()),
            1024,
        )
        .unwrap();
        assert_eq!(bytes, b"hello tar");
        let dest = root.join("out");
        fs::create_dir_all(&dest).unwrap();
        extract_archive(&virt, &dest.to_string_lossy(), None).unwrap();
        assert_eq!(
            fs::read(dest.join("folder").join("inner.txt")).unwrap(),
            b"hello tar"
        );
    }
}
