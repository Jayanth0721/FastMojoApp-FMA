//! Media CRUD, metadata probing, FFmpeg trim/audio-track helpers, and O(1) HTTP 206 byte-range streaming.

use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{
    ConnectInfo, Extension, FromRequest, Multipart, Path as AxumPath, Query, Request, State,
};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use crate::config::{safe_filename, safe_resolve};
use crate::party::extract_viewer_token_with_query;
use crate::system::AppState;

const STREAM_CHUNK_BYTES: usize = 65_536; // 64 KiB O(1) memory chunks (well below 512 KiB SLO cap)
static UPLOAD_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static TRACK_CACHE_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static TRACK_REMUX_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

const FFPROBE_TIMEOUT: Duration = Duration::from_secs(10);
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v"];
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma", "ac3", "eac3"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff", "tif"];

#[derive(Debug, Deserialize)]
pub struct ServeMediaQuery {
    pub audio_track: Option<usize>,
    pub a: Option<usize>,
    #[serde(default)]
    pub downmix: Option<u8>,
    pub party: Option<String>,
    pub ptk: Option<String>,
}

pub(crate) enum RangeDecision {
    Full,
    Partial { start: u64, end: u64 },
    Unsatisfiable,
}

fn json_error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

/// Maps media file extensions to MIME types (matching desktop `backend/services/media.py`).
pub fn media_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "flv" => "video/x-flv",
        "wmv" => "video/x-ms-wmv",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "m4a" | "mp4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wma" => "audio/x-ms-wma",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "tiff" | "tif" => "image/tiff",
        _ => "application/octet-stream",
    }
}

/// Suppresses transient black console windows when spawning CLI tools from a Windows GUI app.
pub(crate) fn hide_console_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Locates `ffmpeg` / `ffprobe` by checking an explicit `native_lib_dir`,
/// `FASTMOJO_NATIVE_LIB_DIR` (`lib<tool>.so` for Android 10+ W^X), the executable's directory,
/// and finally `PATH`.
pub(crate) fn resolve_media_tool(native_lib_dir: Option<&Path>, tool_name: &str) -> Option<PathBuf> {
    if let Some(dir) = native_lib_dir {
        let lib_candidate = dir.join(format!("lib{tool_name}.so"));
        if lib_candidate.is_file() {
            return Some(lib_candidate);
        }
    }
    if let Ok(native_dir) = std::env::var("FASTMOJO_NATIVE_LIB_DIR") {
        let lib_candidate = Path::new(&native_dir).join(format!("lib{tool_name}.so"));
        if lib_candidate.is_file() {
            return Some(lib_candidate);
        }
    }
    let candidates: Vec<String> = if cfg!(windows) {
        vec![format!("{tool_name}.exe"), tool_name.to_string()]
    } else {
        vec![tool_name.to_string()]
    };
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            for cand_name in &candidates {
                let full = exe_dir.join(cand_name);
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for cand_name in &candidates {
            let full = dir.join(cand_name);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

fn locate_binary(name: &str) -> Option<PathBuf> {
    resolve_media_tool(None, name)
}

pub(crate) fn parse_byte_range(headers: &HeaderMap, file_size: u64) -> RangeDecision {
    let Some(raw) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) else {
        return RangeDecision::Full;
    };
    let trimmed = raw.trim();
    let Some(prefix) = trimmed.get(..6) else {
        return RangeDecision::Full;
    };
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return RangeDecision::Full;
    }
    let spec = trimmed[6..].split(',').next().unwrap_or("").trim();
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return RangeDecision::Unsatisfiable;
    };
    if file_size == 0 {
        return RangeDecision::Unsatisfiable;
    }

    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        if end_str.is_empty() {
            return RangeDecision::Unsatisfiable;
        }
        let Ok(suffix) = end_str.parse::<u64>() else {
            return RangeDecision::Unsatisfiable;
        };
        if suffix == 0 {
            return RangeDecision::Unsatisfiable;
        }
        let start = file_size.saturating_sub(suffix);
        return RangeDecision::Partial {
            start,
            end: file_size - 1,
        };
    }

    let Ok(start) = start_str.parse::<u64>() else {
        return RangeDecision::Unsatisfiable;
    };
    if start >= file_size {
        return RangeDecision::Unsatisfiable;
    }

    let end = if end_str.is_empty() {
        file_size - 1
    } else {
        let Ok(parsed_end) = end_str.parse::<u64>() else {
            return RangeDecision::Unsatisfiable;
        };
        if start > parsed_end {
            return RangeDecision::Unsatisfiable;
        }
        parsed_end.min(file_size - 1)
    };

    RangeDecision::Partial { start, end }
}

/// Extracts key/value fields from either `multipart/form-data` or `application/x-www-form-urlencoded`.
async fn extract_form_fields(
    state: &AppState,
    req: Request,
) -> Result<HashMap<String, String>, StatusCode> {
    let ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("multipart/form-data") {
        let mut mp = Multipart::from_request(req, state)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let mut out = HashMap::new();
        while let Some(field) = mp.next_field().await.map_err(|_| StatusCode::BAD_REQUEST)? {
            if let Some(name) = field.name().map(str::to_string) {
                let text = field.text().await.map_err(|_| StatusCode::BAD_REQUEST)?;
                out.insert(name, text);
            }
        }
        Ok(out)
    } else {
        let Form(map): Form<HashMap<String, String>> = Form::from_request(req, state)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        Ok(map)
    }
}

/// Runs a short-lived subprocess (e.g. `ffprobe`) with piped I/O and kills it if `timeout` elapses.
pub(crate) fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Option<std::process::Output> {
    hide_console_window(cmd);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = std::io::Read::read_to_end(&mut r, &mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = std::io::Read::read_to_end(&mut r, &mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return None;
            }
        }
    };
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Some(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn probe_duration_sync(ffprobe_bin: &Path, file_path: &Path) -> Option<f64> {
    let mut cmd = Command::new(ffprobe_bin);
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
    ])
    .arg(file_path);
    let output = run_command_with_timeout(&mut cmd, FFPROBE_TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).trim().parse::<f64>().ok()
}

fn probe_video_meta_sync(ffprobe_bin: &Path, file_path: &Path) -> Value {
    let mut cmd = Command::new(ffprobe_bin);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,codec_name,duration",
        "-show_entries",
        "format=duration",
        "-of",
        "json",
    ])
    .arg(file_path);
    let Some(output) = run_command_with_timeout(&mut cmd, FFPROBE_TIMEOUT) else {
        return json!({});
    };
    if !output.status.success() {
        return json!({});
    }
    let Ok(parsed) = serde_json::from_slice::<Value>(&output.stdout) else {
        return json!({});
    };
    let mut meta = serde_json::Map::new();
    if let Some(dur) = parsed
        .pointer("/format/duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
    {
        meta.insert("duration".to_string(), json!(dur));
    }
    if let Some(st) = parsed.pointer("/streams/0") {
        if let (Some(w), Some(h)) = (st.get("width").and_then(|v| v.as_u64()), st.get("height").and_then(|v| v.as_u64())) {
            if w > 0 && h > 0 {
                meta.insert("width".to_string(), json!(w));
                meta.insert("height".to_string(), json!(h));
            }
        }
        if let Some(codec) = st.get("codec_name").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            meta.insert("codec".to_string(), json!(codec.to_ascii_uppercase()));
        }
        if !meta.contains_key("duration") {
            if let Some(dur) = st
                .get("duration")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok())
            {
                meta.insert("duration".to_string(), json!(dur));
            }
        }
    }
    Value::Object(meta)
}

fn probe_audio_tracks_sync(file_path: &Path) -> Vec<Value> {
    if let Some(ffprobe_bin) = locate_binary("ffprobe") {
        let mut cmd = Command::new(ffprobe_bin);
        cmd.args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index,codec_name,channels,bit_rate:stream_tags=language,title",
            "-of",
            "json",
        ])
        .arg(file_path);
        if let Some(output) = run_command_with_timeout(&mut cmd, FFPROBE_TIMEOUT) {
            if output.status.success() {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&output.stdout) {
                    if let Some(streams) = parsed.get("streams").and_then(|s| s.as_array()) {
                        return streams
                            .iter()
                            .enumerate()
                            .map(|(audio_idx, st)| {
                                let tags = st.get("tags");
                                let lang = tags
                                    .and_then(|t| t.get("language").or_else(|| t.get("LANGUAGE")))
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("und");
                                let title = tags
                                    .and_then(|t| t.get("title").or_else(|| t.get("TITLE")))
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .unwrap_or("");
                                let codec = st
                                    .get("codec_name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_ascii_uppercase();
                                let channels = st.get("channels").and_then(|v| v.as_u64()).unwrap_or(0);
                                let stream_index = st
                                    .get("index")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(audio_idx as u64);
                                let bit_rate = st.get("bit_rate").and_then(|v| {
                                    v.as_str()
                                        .and_then(|s| s.parse::<u64>().ok())
                                        .or_else(|| v.as_u64())
                                });

                                json!({
                                    "audio_index": audio_idx,
                                    "stream_index": stream_index,
                                    "language": lang,
                                    "title": title,
                                    "codec": codec,
                                    "channels": channels,
                                    "bit_rate": bit_rate,
                                })
                            })
                            .collect();
                    }
                }
            }
        }
    }
    probe_tracks_from_path_fallback(file_path).0
}

const SUBTITLE_SIDECAR_EXTENSIONS: &[&str] = &["srt", "vtt", "ass", "ssa", "smi", "sami", "lrc"];
const SIDECAR_BOUNDARY_CHARS: &[char] = &[' ', '.', '_', '-', '(', '['];

fn name_stem_trimmed_lower(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

fn path_stem_trimmed_lower(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

fn subtitle_sidecar_extension(name: &str) -> Option<String> {
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    SUBTITLE_SIDECAR_EXTENSIONS
        .contains(&ext.as_str())
        .then_some(ext)
}

fn sidecar_stem_matches(media_stem: &str, sub_stem: &str) -> bool {
    if media_stem.is_empty() || sub_stem.is_empty() {
        return false;
    }
    if sub_stem == media_stem {
        return true;
    }
    let boundary_ok = |rest: &str| {
        rest.chars()
            .next()
            .map(|c| SIDECAR_BOUNDARY_CHARS.contains(&c))
            .unwrap_or(false)
    };
    if let Some(rest) = sub_stem.strip_prefix(media_stem) {
        if boundary_ok(rest) {
            return true;
        }
    }
    if let Some(rest) = media_stem.strip_prefix(sub_stem) {
        if boundary_ok(rest) {
            return true;
        }
    }
    false
}

fn subtitle_lang_alias(tok: &str) -> Option<&'static str> {
    match tok {
        "en" | "eng" | "english" => Some("en"),
        "hi" | "hin" | "hindi" => Some("hi"),
        "te" | "tel" | "telugu" => Some("te"),
        "ta" | "tam" | "tamil" => Some("ta"),
        "ml" | "mal" | "malayalam" => Some("ml"),
        "kn" | "kan" | "kannada" => Some("kn"),
        "mr" | "mar" | "marathi" => Some("mr"),
        "gu" | "guj" | "gujarati" => Some("gu"),
        "pa" | "pan" | "punjabi" => Some("pa"),
        "bn" | "ben" | "bengali" => Some("bn"),
        "ur" | "urd" | "urdu" => Some("ur"),
        "or" | "ori" | "odia" => Some("or"),
        "as" | "asm" | "assamese" => Some("as"),
        "ne" | "nep" | "nepali" => Some("ne"),
        "si" | "sin" | "sinhala" => Some("si"),
        "es" | "spa" | "spanish" => Some("es"),
        "fr" | "fre" | "fra" | "french" => Some("fr"),
        "de" | "ger" | "deu" | "german" => Some("de"),
        "it" | "ita" | "italian" => Some("it"),
        "pt" | "por" | "portuguese" => Some("pt"),
        "nl" | "dut" | "nld" | "dutch" => Some("nl"),
        "pl" | "pol" | "polish" => Some("pl"),
        "ru" | "rus" | "russian" => Some("ru"),
        "tr" | "tur" | "turkish" => Some("tr"),
        "ar" | "ara" | "arabic" => Some("ar"),
        "fa" | "per" | "fas" | "persian" => Some("fa"),
        "id" | "ind" | "indonesian" => Some("id"),
        "vi" | "vie" | "vietnamese" => Some("vi"),
        "th" | "tha" | "thai" => Some("th"),
        "ja" | "jpn" | "japanese" => Some("ja"),
        "ko" | "kor" | "korean" => Some("ko"),
        "zh" | "chi" | "zho" | "chinese" => Some("zh"),
        "und" => Some("und"),
        _ => None,
    }
}

/// Finds sidecar subtitle files matching the media filename in the same folder.
fn sidecar_subtitle_files(file_path: &Path) -> Vec<PathBuf> {
    let stem = path_stem_trimmed_lower(file_path);
    if stem.is_empty() {
        return Vec::new();
    }
    let Some(parent) = file_path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut media_resolved: Option<PathBuf> = None;
    let mut matches: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() || meta.file_type().is_symlink() {
            continue;
        }
        if subtitle_sidecar_extension(&name).is_none() {
            continue;
        }
        if let Ok(entry_resolved) = std::fs::canonicalize(&path) {
            let media = media_resolved
                .get_or_insert_with(|| std::fs::canonicalize(file_path).unwrap_or_default());
            if !media.as_os_str().is_empty() && media == &entry_resolved {
                continue;
            }
        }
        let sub_stem = path_stem_trimmed_lower(&path);
        if sidecar_stem_matches(&stem, &sub_stem) {
            matches.push(path);
        }
    }
    matches.sort_by(|a, b| {
        let an = a
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let bn = b
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let ar = a
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let br = b
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        an.cmp(&bn).then_with(|| ar.cmp(&br))
    });
    matches
}

fn infer_sidecar_language_from_names(media_name: &str, sub_name: &str) -> (String, String) {
    let stem = name_stem_trimmed_lower(media_name);
    let sub_stem = name_stem_trimmed_lower(sub_name);
    let remainder = sub_stem.strip_prefix(&stem).unwrap_or("");
    let mut lang = "und".to_string();
    for tok in remainder
        .split(|c: char| matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '[' | ']'))
        .filter(|t| !t.is_empty())
    {
        if let Some(mapped) = subtitle_lang_alias(tok) {
            lang = mapped.to_string();
            break;
        }
        if matches!(
            tok,
            "forced" | "sdh" | "cc" | "default" | "full" | "sub" | "subs" | "subtitle" | "subtitles"
        ) {
            continue;
        }
        if tok.chars().all(|c| c.is_alphabetic()) && (2..=3).contains(&tok.chars().count()) {
            lang = tok.to_string();
            break;
        }
    }
    (lang, sub_name.to_string())
}

fn infer_sidecar_language(file_path: &Path, sub_path: &Path) -> (String, String) {
    let media_name = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let sub_name = sub_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    infer_sidecar_language_from_names(media_name, sub_name)
}

fn cp1252_char(byte: u8) -> char {
    match byte {
        0x80 => '\u{20AC}',
        0x81 => '\u{0081}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8D => '\u{008D}',
        0x8E => '\u{017D}',
        0x8F => '\u{008F}',
        0x90 => '\u{0090}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9D => '\u{009D}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        b => b as char,
    }
}

fn decode_subtitle_bytes(raw: &[u8]) -> String {
    if raw.starts_with(&[0xFF, 0xFE]) || raw.starts_with(&[0xFE, 0xFF]) {
        let le = raw.starts_with(&[0xFF, 0xFE]);
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|pair| {
                if le {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(raw) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => raw.iter().map(|&b| cp1252_char(b)).collect(),
    }
}

fn fmt_vtt_ms(ms: u64) -> String {
    let ms = ms.max(0);
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

fn parse_fixed_digits(chars: &[char], pos: usize, count: usize) -> Option<u64> {
    if pos + count > chars.len() {
        return None;
    }
    let mut val = 0u64;
    for i in 0..count {
        let c = chars[pos + i];
        if !c.is_ascii_digit() {
            return None;
        }
        val = val * 10 + c.to_digit(10)? as u64;
    }
    Some(val)
}

fn match_srt_timestamp_at(chars: &[char], start: usize) -> Option<(usize, String)> {
    let mut i = start;
    let mut first_digits = 0usize;
    while i < chars.len() && first_digits < 2 && chars[i].is_ascii_digit() {
        i += 1;
        first_digits += 1;
    }
    if first_digits == 0 || i >= chars.len() || chars[i] != ':' {
        return None;
    }
    let first_val = chars[start..i]
        .iter()
        .collect::<String>()
        .parse::<u64>()
        .ok()?;
    let after = i + 1;
    let second = parse_fixed_digits(chars, after, 2)?;
    let next_pos = after + 2;
    if next_pos < chars.len() && chars[next_pos] == ':' {
        let after2 = next_pos + 1;
        if let Some(third) = parse_fixed_digits(chars, after2, 2) {
            let sep_pos = after2 + 2;
            if sep_pos < chars.len() && (chars[sep_pos] == ',' || chars[sep_pos] == '.') {
                if let Some(ms) = parse_fixed_digits(chars, sep_pos + 1, 3) {
                    let end = sep_pos + 4;
                    if end >= chars.len() || !chars[end].is_ascii_digit() {
                        return Some((
                            end - start,
                            format!("{first_val:02}:{second:02}:{third:02}.{ms:03}"),
                        ));
                    }
                }
            }
        }
    }
    let sep_pos = after + 2;
    if sep_pos < chars.len() && (chars[sep_pos] == ',' || chars[sep_pos] == '.') {
        if let Some(ms) = parse_fixed_digits(chars, sep_pos + 1, 3) {
            let end = sep_pos + 4;
            if end >= chars.len() || !chars[end].is_ascii_digit() {
                return Some((
                    end - start,
                    format!("00:{first_val:02}:{second:02}.{ms:03}"),
                ));
            }
        }
    }
    None
}

fn normalize_srt_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let prev_is_digit = i > 0 && chars[i - 1].is_ascii_digit();
        if !prev_is_digit {
            if let Some((consumed, formatted)) = match_srt_timestamp_at(&chars, i) {
                out.push_str(&formatted);
                i += consumed;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn srt_to_webvtt(raw: &str) -> String {
    let cleaned = raw.trim_start_matches('\u{feff}');
    let body = cleaned
        .split('\n')
        .map(|line| {
            if line.contains("-->") {
                normalize_srt_line(line)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("WEBVTT\n\n{}\n", body.trim())
}

fn ass_time_to_vtt(value: &str) -> Option<String> {
    let v = value.trim();
    let sep = v.rfind(|c| c == '.' || c == ':')?;
    let (left, frac) = v.split_at(sep);
    let frac = &frac[1..];
    if frac.is_empty() || frac.len() > 3 || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = left.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let hours_s = parts[0];
    let minutes_s = parts[1];
    let seconds_s = parts[2];
    if hours_s.is_empty() || !hours_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if minutes_s.len() != 2
        || seconds_s.len() != 2
        || !minutes_s.chars().all(|c| c.is_ascii_digit())
        || !seconds_s.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let hours: u64 = hours_s.parse().ok()?;
    let minutes: u64 = minutes_s.parse().ok()?;
    let seconds: u64 = seconds_s.parse().ok()?;
    let millis = format!("{frac:0<3}");
    Some(format!(
        "{hours:02}:{minutes:02}:{seconds:02}.{millis}"
    ))
}

fn strip_ass_override_tags(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            rest = &after[close + 1..];
        } else {
            out.push_str(&rest[open..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn ass_to_webvtt(raw: &str) -> String {
    let mut start_idx = 1usize;
    let mut end_idx = 2usize;
    let mut text_idx = 9usize;
    let mut num_fields = 10usize;
    let mut cues: Vec<String> = Vec::new();
    for line in raw.split('\n') {
        let stripped = line.trim();
        let lower = stripped.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("format:") {
            let cols: Vec<&str> = rest.split(',').map(|c| c.trim()).collect();
            if let (Some(s), Some(e), Some(t)) = (
                cols.iter().position(|c| *c == "start"),
                cols.iter().position(|c| *c == "end"),
                cols.iter().position(|c| *c == "text"),
            ) {
                start_idx = s;
                end_idx = e;
                text_idx = t;
                num_fields = cols.len().max(1);
            }
        } else if lower.starts_with("dialogue:") {
            let rest = &stripped[9..];
            let limit = num_fields.max(1);
            let parts: Vec<&str> = rest.splitn(limit, ',').collect();
            let needed = start_idx.max(end_idx).max(text_idx);
            if parts.len() <= needed {
                continue;
            }
            let Some(start_t) = ass_time_to_vtt(parts[start_idx]) else {
                continue;
            };
            let Some(end_t) = ass_time_to_vtt(parts[end_idx]) else {
                continue;
            };
            let text = strip_ass_override_tags(parts[text_idx])
                .replace("\\N", "\n")
                .replace("\\n", "\n")
                .replace("\\h", " ");
            let text = text.trim();
            if !text.is_empty() {
                cues.push(format!("{start_t} --> {end_t}\n{text}"));
            }
        }
    }
    if cues.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
    }
}

fn html_unescape_basic(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let mut decoded: Option<String> = None;
        let mut consumed = 0usize;
        if let Some(semi) = tail.find(';') {
            let ent = &tail[1..semi];
            let mapped = match ent {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                "nbsp" => Some("\u{00A0}".to_string()),
                _ => {
                    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    } else if let Some(dec) = ent.strip_prefix('#') {
                        dec.parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    } else {
                        None
                    }
                }
            };
            if let Some(val) = mapped {
                decoded = Some(val);
                consumed = semi + 1;
            }
        }
        if let Some(val) = decoded {
            out.push_str(&val);
            rest = &tail[consumed..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn smi_parse_start(tag: &str) -> Option<u64> {
    let lower = tag.to_ascii_lowercase();
    let idx = lower.find("start")?;
    let rest = lower[idx + 5..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest
        .strip_prefix('"')
        .or_else(|| rest.strip_prefix('\''))
        .unwrap_or(rest);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

fn smi_strip_markup(fragment: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while i < fragment.len() {
        if fragment.as_bytes()[i] == b'<' {
            if let Some(rel) = fragment[i..].find('>') {
                let end = i + rel + 1;
                let tag = fragment[i..end].to_ascii_lowercase();
                if tag.starts_with("<br")
                    && matches!(tag.as_bytes().get(3), Some(b'>') | Some(b' ') | Some(b'/'))
                {
                    out.push('\n');
                }
                i = end;
            } else {
                out.push_str(&fragment[i..]);
                break;
            }
        } else {
            let next = fragment[i..]
                .find('<')
                .map(|r| i + r)
                .unwrap_or(fragment.len());
            out.push_str(&fragment[i..next]);
            i = next;
        }
    }
    html_unescape_basic(&out).trim().to_string()
}

fn smi_to_webvtt(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut syncs: Vec<(u64, String)> = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel) = lower[pos..].find("<sync") else {
            break;
        };
        let abs = pos + rel;
        let Some(gt_rel) = raw[abs..].find('>') else {
            break;
        };
        let gt = abs + gt_rel;
        let start_ms = smi_parse_start(&raw[abs..gt]);
        let body_start = gt + 1;
        let next_sync = lower[body_start..]
            .find("<sync")
            .map(|r| body_start + r);
        let next_body = lower[body_start..]
            .find("</body>")
            .map(|r| body_start + r);
        let body_end = match (next_sync, next_body) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => raw.len(),
        };
        if let Some(ms) = start_ms {
            let text = smi_strip_markup(&raw[body_start..body_end]);
            syncs.push((ms, text));
        }
        if body_end >= raw.len() {
            break;
        }
        pos = body_end.max(abs + 1);
    }
    let mut cues: Vec<String> = Vec::new();
    for (i, (ms, text)) in syncs.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let mut end_ms = if i + 1 < syncs.len() {
            syncs[i + 1].0
        } else {
            ms.saturating_add(4000)
        };
        if end_ms <= *ms {
            end_ms = ms.saturating_add(500);
        }
        cues.push(format!(
            "{} --> {}\n{}",
            fmt_vtt_ms(*ms),
            fmt_vtt_ms(end_ms),
            text
        ));
    }
    if cues.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
    }
}

fn parse_lrc_tag_ms(tag: &str) -> Option<u64> {
    let (min_s, rest) = tag.split_once(':')?;
    if min_s.is_empty()
        || min_s.len() > 3
        || !min_s.chars().all(|c| c.is_ascii_digit())
        || rest.len() < 2
    {
        return None;
    }
    let sec_s = &rest[..2];
    if !sec_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let after = &rest[2..];
    let millis = if after.is_empty() {
        0u64
    } else {
        let mut chars = after.chars();
        let sep = chars.next()?;
        if sep != '.' && sep != ':' {
            return None;
        }
        let frac = &after[1..];
        if frac.is_empty()
            || frac.len() > 3
            || !frac.chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let val: u64 = frac.parse().ok()?;
        match frac.len() {
            1 => val * 100,
            2 => val * 10,
            _ => val,
        }
    };
    let minutes: u64 = min_s.parse().ok()?;
    let seconds: u64 = sec_s.parse().ok()?;
    Some(minutes * 60_000 + seconds * 1000 + millis)
}

fn parse_lrc_line(line: &str) -> (Vec<u64>, String) {
    let mut times: Vec<u64> = Vec::new();
    let mut text = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find(']') {
            if close > 0 {
                if let Some(ms) = parse_lrc_tag_ms(&after[..close]) {
                    times.push(ms);
                }
                rest = &after[close + 1..];
                continue;
            }
            text.push('[');
            rest = after;
        } else {
            text.push_str(&rest[open..]);
            rest = "";
            break;
        }
    }
    if !rest.is_empty() {
        text.push_str(rest);
    }
    (times, text.trim().to_string())
}

fn lrc_to_webvtt(raw: &str) -> String {
    let mut items: Vec<(u64, String)> = Vec::new();
    for line in raw.split('\n') {
        let (times, text) = parse_lrc_line(line);
        for ms in times {
            items.push((ms, text.clone()));
        }
    }
    items.sort_by_key(|item| item.0);
    let mut cues: Vec<String> = Vec::new();
    for (i, (ms, text)) in items.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let mut end_ms = if i + 1 < items.len() {
            items[i + 1].0
        } else {
            ms.saturating_add(4000)
        };
        if end_ms <= *ms {
            end_ms = ms.saturating_add(500).max(end_ms);
        }
        cues.push(format!(
            "{} --> {}\n{}",
            fmt_vtt_ms(*ms),
            fmt_vtt_ms(end_ms),
            text
        ));
    }
    if cues.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
    }
}

fn vtt_starts_with_header(text: &str) -> bool {
    text.get(..6)
        .map(|prefix| prefix.eq_ignore_ascii_case("WEBVTT"))
        .unwrap_or(false)
}

const MAX_SUBTITLE_BYTES: u64 = 8 * 1024 * 1024;

fn subtitle_bytes_to_webvtt(
    ext: &str,
    raw_bytes: &[u8],
) -> Result<String, (StatusCode, &'static str)> {
    if raw_bytes.len() as u64 > MAX_SUBTITLE_BYTES {
        return Err((StatusCode::BAD_REQUEST, "Subtitle file too large"));
    }
    let raw = decode_subtitle_bytes(raw_bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let stripped = raw.trim_start_matches(|c| c == '\u{feff}' || c == ' ' || c == '\t' || c == '\n');
    if ext == "vtt" || vtt_starts_with_header(stripped) {
        let body = stripped.trim();
        return Ok(if vtt_starts_with_header(body) {
            format!("{body}\n")
        } else {
            format!("WEBVTT\n\n{body}\n")
        });
    }
    match ext.as_str() {
        "srt" => Ok(srt_to_webvtt(&raw)),
        "ass" | "ssa" => Ok(ass_to_webvtt(&raw)),
        "smi" | "sami" => Ok(smi_to_webvtt(&raw)),
        "lrc" => Ok(lrc_to_webvtt(&raw)),
        _ => Err((StatusCode::BAD_REQUEST, "Unsupported external subtitle format")),
    }
}

fn extract_sidecar_subtitle_webvtt(sub_path: &Path) -> Result<String, (StatusCode, &'static str)> {
    let meta = std::fs::metadata(sub_path)
        .map_err(|_| (StatusCode::NOT_FOUND, "Subtitle file not found"))?;
    if meta.len() > MAX_SUBTITLE_BYTES {
        return Err((StatusCode::BAD_REQUEST, "Subtitle file too large"));
    }
    let raw_bytes = std::fs::read(sub_path)
        .map_err(|_| (StatusCode::NOT_FOUND, "Subtitle file not found"))?;
    let ext = sub_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    subtitle_bytes_to_webvtt(ext, &raw_bytes)
}

fn probe_embedded_subtitle_tracks_sync(file_path: &Path) -> Vec<Value> {
    if let Some(ffprobe_bin) = locate_binary("ffprobe") {
        let mut cmd = Command::new(ffprobe_bin);
        cmd.args([
            "-v",
            "error",
            "-select_streams",
            "s",
            "-show_entries",
            "stream=index,codec_name:stream_tags=language,title",
            "-of",
            "json",
        ])
        .arg(file_path);
        if let Some(output) = run_command_with_timeout(&mut cmd, FFPROBE_TIMEOUT) {
            if output.status.success() {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&output.stdout) {
                    if let Some(streams) = parsed.get("streams").and_then(|s| s.as_array()) {
                        return streams
                            .iter()
                            .enumerate()
                            .map(|(sub_idx, st)| {
                                let tags = st.get("tags");
                                let lang = tags
                                    .and_then(|t| t.get("language").or_else(|| t.get("LANGUAGE")))
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("und");
                                let title = tags
                                    .and_then(|t| t.get("title").or_else(|| t.get("TITLE")))
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .unwrap_or("");
                                let codec = st
                                    .get("codec_name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_ascii_uppercase();
                                let stream_index = st
                                    .get("index")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(sub_idx as u64);
                                json!({
                                    "sub_index": sub_idx,
                                    "stream_index": stream_index,
                                    "language": lang,
                                    "title": title,
                                    "codec": codec,
                                })
                            })
                            .collect();
                    }
                }
            }
        }
    }
    probe_tracks_from_path_fallback(file_path).1
}

/// Returns embedded subtitle streams plus matching external sidecar subtitle files.
fn probe_subtitle_tracks_sync(file_path: &Path) -> Vec<Value> {
    let mut tracks = probe_embedded_subtitle_tracks_sync(file_path);
    let embedded_count = tracks.len();
    for (offset, sub_path) in sidecar_subtitle_files(file_path).into_iter().enumerate() {
        let (lang, title) = infer_sidecar_language(file_path, &sub_path);
        let codec = sub_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        tracks.push(json!({
            "sub_index": embedded_count + offset,
            "stream_index": embedded_count + offset,
            "language": lang,
            "title": title,
            "codec": codec,
        }));
    }
    tracks
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HookSidecarCandidate {
    id: String,
    name: String,
}

fn is_valid_hook_sidecar_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("s_") else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_hook_media_item_id(id: &str) -> bool {
    let Some((prefix, rest)) = id.split_once('_') else {
        return false;
    };
    (prefix == "v" || prefix == "a" || prefix == "i")
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
}

fn sanitize_hook_media_name(raw: &str) -> String {
    let name = raw.trim();
    if name.is_empty()
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return String::new();
    }
    name.to_string()
}

/// Parses the platform hook payload:
/// `{"media_name":"Movie.mkv","sidecars":[{"id":"s_123","name":"Movie.en.srt"}]}`.
fn parse_hook_sidecar_payload(raw: &str) -> (String, Vec<HookSidecarCandidate>) {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return (String::new(), Vec::new());
    };
    let media_name = sanitize_hook_media_name(
        value
            .get("media_name")
            .and_then(Value::as_str)
            .unwrap_or(""),
    );
    let mut out: Vec<HookSidecarCandidate> = Vec::new();
    if let Some(arr) = value.get("sidecars").and_then(Value::as_array) {
        for item in arr {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(name) = item.get("name").and_then(Value::as_str) else {
                continue;
            };
            let name = name.trim();
            if !is_valid_hook_sidecar_id(id)
                || name.is_empty()
                || name.starts_with('.')
                || name.contains('/')
                || name.contains('\\')
                || name.contains('\0')
                || subtitle_sidecar_extension(name).is_none()
            {
                continue;
            }
            out.push(HookSidecarCandidate {
                id: id.to_string(),
                name: name.to_string(),
            });
        }
    }
    (media_name, out)
}

fn match_hook_sidecars(
    media_name: &str,
    candidates: Vec<HookSidecarCandidate>,
) -> Vec<HookSidecarCandidate> {
    let stem = name_stem_trimmed_lower(media_name);
    if stem.is_empty() {
        return Vec::new();
    }
    let mut matched: Vec<HookSidecarCandidate> = candidates
        .into_iter()
        .filter(|c| sidecar_stem_matches(&stem, &name_stem_trimmed_lower(&c.name)))
        .collect();
    matched.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    matched.retain(|c| seen.insert(c.id.clone()));
    matched
}

fn append_hook_sidecar_tracks(
    media_name: &str,
    candidates: Vec<HookSidecarCandidate>,
    subtitles: &mut Vec<Value>,
) {
    let embedded_count = subtitles.len();
    for (offset, sidecar) in match_hook_sidecars(media_name, candidates).into_iter().enumerate() {
        let (language, title) = infer_sidecar_language_from_names(media_name, &sidecar.name);
        let codec = subtitle_sidecar_extension(&sidecar.name)
            .unwrap_or_default()
            .to_ascii_uppercase();
        subtitles.push(json!({
            "sub_index": embedded_count + offset,
            "stream_index": embedded_count + offset,
            "language": language,
            "title": title,
            "codec": codec,
        }));
    }
}

#[cfg(unix)]
fn read_hook_fd_bounded(fd: i32) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    use std::io::Read;
    use std::os::unix::io::FromRawFd;
    if fd < 0 {
        return Err((StatusCode::NOT_FOUND, "Subtitle file not accessible"));
    }
    // SAFETY: Kotlin ContentResolver.openFileDescriptor().detachFd() transfers FD ownership here.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut buf = Vec::new();
    if file
        .by_ref()
        .take(MAX_SUBTITLE_BYTES + 1)
        .read_to_end(&mut buf)
        .is_err()
    {
        return Err((StatusCode::NOT_FOUND, "Subtitle file not accessible"));
    }
    if buf.len() as u64 > MAX_SUBTITLE_BYTES {
        return Err((StatusCode::BAD_REQUEST, "Subtitle file too large"));
    }
    Ok(buf)
}

#[cfg(unix)]
fn extract_hook_subtitle_webvtt_sync(
    hook: &LocalMediaHook,
    item_id: &str,
    sub_track: usize,
) -> Result<String, (StatusCode, &'static str)> {
    let raw_payload = (hook.list_sidecars)(item_id);
    let (media_name, candidates) = parse_hook_sidecar_payload(&raw_payload);
    let sidecars = if media_name.is_empty() {
        Vec::new()
    } else {
        match_hook_sidecars(&media_name, candidates)
    };
    let embedded_count = {
        use std::os::unix::io::FromRawFd;
        let iid = item_id.to_string();
        let fd = (hook.open_fd)(&iid);
        if fd < 0 {
            return Err((StatusCode::NOT_FOUND, "Local media item not accessible"));
        }
        // SAFETY: openLocalMediaFd returns an owned fd.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        probe_tracks_from_file_fallback(&mut file).1.len()
    };
    if sub_track < embedded_count {
        return Err((
            StatusCode::BAD_REQUEST,
            "Embedded subtitle extraction is unavailable for MediaStore items",
        ));
    }
    let Some(sidecar) = sidecars.get(sub_track - embedded_count) else {
        return Err((StatusCode::BAD_REQUEST, "Subtitle track unavailable"));
    };
    let ext = subtitle_sidecar_extension(&sidecar.name).unwrap_or_default();
    let sid = sidecar.id.clone();
    let fd = (hook.open_fd)(&sid);
    if fd < 0 {
        return Err((StatusCode::NOT_FOUND, "Subtitle file not accessible"));
    }
    let raw_bytes = read_hook_fd_bounded(fd)?;
    subtitle_bytes_to_webvtt(&ext, &raw_bytes)
}

fn ebml_vint_id(buf: &[u8], pos: usize) -> Option<(u32, usize)> {
    let first = *buf.get(pos)?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4 || pos + len > buf.len() {
        return None;
    }
    let mut val = 0u32;
    for b in &buf[pos..pos + len] {
        val = (val << 8) | (*b as u32);
    }
    Some((val, pos + len))
}

fn ebml_vint_size(buf: &[u8], pos: usize) -> Option<(u64, usize)> {
    let first = *buf.get(pos)?;
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || pos + len > buf.len() {
        return None;
    }
    let mask = if len == 8 { 0 } else { 1u8 << (8 - len) };
    let mut val = (first & !mask) as u64;
    let mut all_ones = (first & !mask) == (!mask & 0xFF);
    for &b in &buf[pos + 1..pos + len] {
        if b != 0xFF {
            all_ones = false;
        }
        val = (val << 8) | (b as u64);
    }
    if all_ones {
        Some((u64::MAX, pos + len))
    } else {
        Some((val, pos + len))
    }
}

fn map_mkv_codec_id(codec_id: &str) -> String {
    let up = codec_id.trim().to_ascii_uppercase();
    if up.starts_with("A_EAC3") {
        "EAC3".to_string()
    } else if up.starts_with("A_AC3") {
        "AC3".to_string()
    } else if up.starts_with("A_DTS") {
        "DTS".to_string()
    } else if up.starts_with("A_TRUEHD") {
        "TRUEHD".to_string()
    } else if up.starts_with("A_AAC") {
        "AAC".to_string()
    } else if up.starts_with("A_FLAC") {
        "FLAC".to_string()
    } else if up.starts_with("A_OPUS") {
        "OPUS".to_string()
    } else if up.starts_with("A_VORBIS") {
        "VORBIS".to_string()
    } else if up.starts_with("A_MPEG/L3") {
        "MP3".to_string()
    } else if up.starts_with("S_TEXT/UTF8") {
        "SUBRIP".to_string()
    } else if up.starts_with("S_TEXT/ASS") || up.starts_with("S_TEXT/SSA") {
        "ASS".to_string()
    } else if up.starts_with("S_HDMV/PGS") {
        "HDMV_PGS_SUBTITLE".to_string()
    } else {
        up.trim_start_matches("A_")
            .trim_start_matches("S_")
            .to_string()
    }
}

fn parse_mkv_tracks_section(tracks_bytes: &[u8]) -> (Vec<Value>, Vec<Value>) {
    let mut audio = Vec::new();
    let mut subs = Vec::new();
    let mut pos = 0usize;
    let mut total_tracks = 0u64;
    while pos < tracks_bytes.len() {
        let Some((id, next)) = ebml_vint_id(tracks_bytes, pos) else {
            break;
        };
        let Some((size, body_start)) = ebml_vint_size(tracks_bytes, next) else {
            break;
        };
        let body_end = if size == u64::MAX {
            tracks_bytes.len()
        } else {
            body_start.saturating_add(size as usize).min(tracks_bytes.len())
        };
        if body_end <= body_start {
            break;
        }
        if id == 0xAE {
            let entry = &tracks_bytes[body_start..body_end];
            let mut ep = 0usize;
            let mut track_type = 0u64;
            let mut stream_idx = total_tracks;
            let mut codec_id = String::new();
            let mut lang = String::new();
            let mut title = String::new();
            let mut channels = 0u64;
            while ep < entry.len() {
                let Some((fid, fnext)) = ebml_vint_id(entry, ep) else {
                    break;
                };
                let Some((fsize, fstart)) = ebml_vint_size(entry, fnext) else {
                    break;
                };
                let fend = if fsize == u64::MAX {
                    entry.len()
                } else {
                    fstart.saturating_add(fsize as usize).min(entry.len())
                };
                let fdata = &entry[fstart..fend];
                match fid {
                    0xD7 => {
                        let mut v = 0u64;
                        for &b in fdata.iter().take(8) {
                            v = (v << 8) | (b as u64);
                        }
                        if v > 0 {
                            stream_idx = v - 1;
                        }
                    }
                    0x83 => {
                        let mut v = 0u64;
                        for &b in fdata.iter().take(8) {
                            v = (v << 8) | (b as u64);
                        }
                        track_type = v;
                    }
                    0x86 => {
                        codec_id = String::from_utf8_lossy(fdata)
                            .trim_matches('\0')
                            .to_string();
                    }
                    0x22B59C | 0x22B59D => {
                        let candidate = String::from_utf8_lossy(fdata)
                            .trim_matches('\0')
                            .trim()
                            .to_string();
                        if !candidate.is_empty() && (lang.is_empty() || fid == 0x22B59D) {
                            lang = candidate;
                        }
                    }
                    0x536E => {
                        title = String::from_utf8_lossy(fdata)
                            .trim_matches('\0')
                            .trim()
                            .to_string();
                    }
                    0xE1 => {
                        let mut ap = 0usize;
                        while ap < fdata.len() {
                            let Some((aid, anext)) = ebml_vint_id(fdata, ap) else {
                                break;
                            };
                            let Some((asize, astart)) = ebml_vint_size(fdata, anext) else {
                                break;
                            };
                            let aend = astart.saturating_add(asize as usize).min(fdata.len());
                            if aid == 0x9F {
                                let mut ch = 0u64;
                                for &b in fdata[astart..aend].iter().take(4) {
                                    ch = (ch << 8) | (b as u64);
                                }
                                channels = ch;
                            }
                            ap = aend.max(ap + 1);
                        }
                    }
                    _ => {}
                }
                ep = fend.max(ep + 1);
            }
            if track_type == 2 {
                let idx = audio.len();
                audio.push(json!({
                    "audio_index": idx,
                    "stream_index": stream_idx,
                    "language": if lang.is_empty() { "und" } else { lang.as_str() },
                    "title": title,
                    "codec": map_mkv_codec_id(&codec_id),
                    "channels": channels,
                    "bit_rate": Value::Null,
                }));
            } else if track_type == 17 {
                let idx = subs.len();
                subs.push(json!({
                    "sub_index": idx,
                    "stream_index": stream_idx,
                    "language": if lang.is_empty() { "und" } else { lang.as_str() },
                    "title": title,
                    "codec": map_mkv_codec_id(&codec_id),
                }));
            }
            total_tracks += 1;
        }
        pos = body_end.max(pos + 1);
    }
    (audio, subs)
}

pub(crate) fn parse_mkv_tracks_from_bytes(buf: &[u8]) -> (Vec<Value>, Vec<Value>) {
    const TRACKS_TAG: [u8; 4] = [0x16, 0x54, 0xAE, 0x6B];
    let mut scan = 0usize;
    while let Some(rel) = buf[scan..].windows(4).position(|w| w == TRACKS_TAG) {
        let abs = scan + rel;
        if let Some((size, body_start)) = ebml_vint_size(buf, abs + 4) {
            let body_end = if size == u64::MAX {
                buf.len()
            } else {
                body_start.saturating_add(size as usize).min(buf.len())
            };
            if body_end > body_start && body_end - body_start <= 2 * 1024 * 1024 {
                let parsed = parse_mkv_tracks_section(&buf[body_start..body_end]);
                if !parsed.0.is_empty() || !parsed.1.is_empty() {
                    return parsed;
                }
            }
        }
        scan = abs + 4;
    }
    (Vec::new(), Vec::new())
}

fn probe_tracks_from_file_fallback(file: &mut std::fs::File) -> (Vec<Value>, Vec<Value>) {
    use std::io::Read;
    use std::io::Seek;

    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return (Vec::new(), Vec::new());
    };
    let head_len = (len.min(4 * 1024 * 1024)) as usize;
    let mut buf = vec![0u8; head_len];
    if file.seek(SeekFrom::Start(0)).is_err() || file.read_exact(&mut buf).is_err() {
        return (Vec::new(), Vec::new());
    }
    let head_res = parse_mkv_tracks_from_bytes(&buf);
    if !head_res.0.is_empty() || !head_res.1.is_empty() {
        return head_res;
    }
    if len > 4 * 1024 * 1024 {
        let tail_start = len.saturating_sub(2 * 1024 * 1024);
        let tail_len = (len - tail_start) as usize;
        let mut tail_buf = vec![0u8; tail_len];
        if file.seek(SeekFrom::Start(tail_start)).is_ok() && file.read_exact(&mut tail_buf).is_ok() {
            return parse_mkv_tracks_from_bytes(&tail_buf);
        }
    }
    (Vec::new(), Vec::new())
}

fn probe_tracks_from_path_fallback(file_path: &Path) -> (Vec<Value>, Vec<Value>) {
    let Ok(mut f) = std::fs::File::open(file_path) else {
        return (Vec::new(), Vec::new());
    };
    probe_tracks_from_file_fallback(&mut f)
}

#[derive(Debug, Deserialize)]
pub struct SubtitleTrackQuery {
    pub track: Option<usize>,
}

fn extract_embedded_subtitle_webvtt_sync(
    file_path: &Path,
    sub_track: usize,
) -> Result<String, (StatusCode, &'static str)> {
    let Some(ffmpeg_bin) = locate_binary("ffmpeg") else {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "ffmpeg is required to extract embedded subtitles"));
    };
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.arg("-y")
        .arg("-i")
        .arg(file_path)
        .args(["-map"])
        .arg(format!("0:s:{sub_track}"))
        .args(["-f", "webvtt", "pipe:1"]);
    let Some(out) = run_command_with_timeout(&mut cmd, Duration::from_secs(45)) else {
        return Err((StatusCode::BAD_REQUEST, "Subtitle extraction failed"));
    };
    let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || !txt.starts_with("WEBVTT") {
        return Err((
            StatusCode::BAD_REQUEST,
            "Subtitle track unavailable or image-based (PGS/VOBSUB cannot render as text)",
        ));
    }
    Ok(format!("{txt}\n"))
}

fn extract_subtitle_webvtt_sync(
    file_path: &Path,
    sub_track: usize,
) -> Result<String, (StatusCode, &'static str)> {
    let embedded = probe_embedded_subtitle_tracks_sync(file_path);
    if sub_track < embedded.len() {
        return extract_embedded_subtitle_webvtt_sync(file_path, sub_track);
    }
    let sidecars = sidecar_subtitle_files(file_path);
    let sidecar_idx = sub_track - embedded.len();
    let Some(sub_path) = sidecars.get(sidecar_idx) else {
        return Err((StatusCode::BAD_REQUEST, "Subtitle track unavailable"));
    };
    extract_sidecar_subtitle_webvtt(sub_path)
}

fn track_cache_filename(
    file_path: &Path,
    src_meta: &std::fs::Metadata,
    audio_track: usize,
) -> String {
    let fname = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let mtime_nanos = src_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in file_path.to_string_lossy().as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^= src_meta.len();
    hash = hash.wrapping_mul(0x100000001b3);
    hash ^= mtime_nanos as u64;
    hash = hash.wrapping_mul(0x100000001b3);
    hash ^= (mtime_nanos >> 64) as u64;
    hash = hash.wrapping_mul(0x100000001b3);
    format!("{fname}.{hash:016x}.a{audio_track}.mp4")
}

fn acquire_track_remux_lock(cache_key: &str) -> Result<Arc<Mutex<()>>, (StatusCode, &'static str)> {
    let map_mutex = TRACK_REMUX_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map_mutex
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Track lock poisoned"))?;
    if guard.len() > 256 {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    Ok(Arc::clone(
        guard
            .entry(cache_key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    ))
}

fn run_ffmpeg_audio_remux(
    file_path: &Path,
    tmp_out: &Path,
    audio_track: usize,
) -> Result<(), (StatusCode, &'static str)> {
    let Some(ffmpeg_bin) = locate_binary("ffmpeg") else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "ffmpeg is required to switch audio tracks",
        ));
    };

    let mut cmd = Command::new(ffmpeg_bin);
    hide_console_window(&mut cmd);
    let output = cmd
        .arg("-y")
        .arg("-i")
        .arg(file_path)
        .args(["-map", "0:v:0?", "-map"])
        .arg(format!("0:a:{audio_track}"))
        .args([
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(tmp_out)
        .output();

    if !output.map(|o| o.status.success()).unwrap_or(false) {
        return Err((StatusCode::BAD_REQUEST, "Unable to select requested audio track"));
    }
    Ok(())
}

fn is_valid_cached_track(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

fn ensure_audio_track_mp4_with_runner<F>(
    uploads_dir: &Path,
    file_path: &Path,
    audio_track: usize,
    remux_fn: F,
) -> Result<PathBuf, (StatusCode, &'static str)>
where
    F: FnOnce(&Path, &Path, usize) -> Result<(), (StatusCode, &'static str)>,
{
    let src_meta = std::fs::metadata(file_path)
        .map_err(|_| (StatusCode::NOT_FOUND, "Media file not found"))?;
    let cache_dir = uploads_dir.join(".track_cache");
    std::fs::create_dir_all(&cache_dir)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Failed creating track cache"))?;
    let cache_name = track_cache_filename(file_path, &src_meta, audio_track);
    let cached = cache_dir.join(&cache_name);

    // Pre-lock fast path is race-free because `cached` is only published via atomic rename.
    if is_valid_cached_track(&cached) {
        return Ok(cached);
    }

    let lock_key = cached.to_string_lossy().into_owned();
    let per_key_mutex = acquire_track_remux_lock(&lock_key)?;
    let _remux_guard = per_key_mutex
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Track lock poisoned"))?;

    // Re-check after acquiring per-key lock so concurrent callers reuse completed remux.
    if is_valid_cached_track(&cached) {
        return Ok(cached);
    }

    let seq = TRACK_CACHE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = cache_dir.join(format!(
        ".{cache_name}.{}.{}.tmp.mp4",
        std::process::id(),
        seq
    ));

    let remux_res = remux_fn(file_path, &tmp_path, audio_track);
    if let Err(err) = remux_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if !is_valid_cached_track(&tmp_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err((StatusCode::BAD_REQUEST, "Unable to select requested audio track"));
    }
    if std::fs::rename(&tmp_path, &cached).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed finalizing audio track cache",
        ));
    }
    Ok(cached)
}

#[derive(Debug, Deserialize)]
pub struct AudioStreamQuery {
    pub track: Option<usize>,
    pub t: Option<f64>,
    pub live: Option<u8>,
}

struct ChildKillGuard(Option<std::process::Child>);

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn stream_live_audio_mp3_response(
    file_path: &Path,
    audio_track: usize,
    start_sec: f64,
) -> Response {
    let Some(ffmpeg_bin) = locate_binary("ffmpeg") else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "ffmpeg is required to switch audio tracks",
        );
    };
    let mut cmd = Command::new(ffmpeg_bin);
    hide_console_window(&mut cmd);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    let safe_start = if start_sec.is_finite() && start_sec > 0.05 {
        start_sec
    } else {
        0.0
    };
    if safe_start > 0.05 {
        cmd.args(["-ss", &format!("{safe_start:.3}")]);
    }
    cmd.arg("-i")
        .arg(file_path)
        .args(["-vn", "-sn", "-dn", "-map"])
        .arg(format!("0:a:{audio_track}"))
        .args([
            "-ac",
            "2",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "192k",
            "-flush_packets",
            "1",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Unable to start audio track decoder",
            )
        }
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed capturing audio stream output",
        );
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(16);
    std::thread::spawn(move || {
        use std::io::Read;
        let _guard = ChildKillGuard(Some(child));
        let mut buf = [0u8; 16384];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx
                        .blocking_send(Ok(bytes::Bytes::copy_from_slice(&buf[..n])))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "audio/mpeg"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

fn run_ffmpeg_audio_only_m4a(
    file_path: &Path,
    tmp_out: &Path,
    audio_track: usize,
) -> Result<(), (StatusCode, &'static str)> {
    let Some(ffmpeg_bin) = locate_binary("ffmpeg") else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "ffmpeg is required to switch audio tracks",
        ));
    };

    let mut cmd = Command::new(ffmpeg_bin);
    hide_console_window(&mut cmd);
    let output = cmd
        .arg("-y")
        .arg("-i")
        .arg(file_path)
        .args(["-vn", "-sn", "-dn", "-map"])
        .arg(format!("0:a:{audio_track}"))
        .args([
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(tmp_out)
        .output();

    if !output.map(|o| o.status.success()).unwrap_or(false) {
        return Err((StatusCode::BAD_REQUEST, "Unable to select requested audio track"));
    }
    Ok(())
}

fn ensure_audio_only_m4a_sync(
    uploads_dir: &Path,
    file_path: &Path,
    audio_track: usize,
) -> Result<PathBuf, (StatusCode, &'static str)> {
    let src_meta = std::fs::metadata(file_path)
        .map_err(|_| (StatusCode::NOT_FOUND, "Media file not found"))?;
    let cache_dir = uploads_dir.join(".track_cache");
    std::fs::create_dir_all(&cache_dir)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Failed creating track cache"))?;
    let cache_name = format!(
        "aud.ac2.{}",
        track_cache_filename(file_path, &src_meta, audio_track).replace(".mp4", ".m4a")
    );
    let cached = cache_dir.join(&cache_name);
    if is_valid_cached_track(&cached) {
        return Ok(cached);
    }

    let lock_key = cached.to_string_lossy().into_owned();
    let per_key_mutex = acquire_track_remux_lock(&lock_key)?;
    let _remux_guard = per_key_mutex
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Track lock poisoned"))?;
    if is_valid_cached_track(&cached) {
        return Ok(cached);
    }

    let seq = TRACK_CACHE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = cache_dir.join(format!(
        ".{cache_name}.{}.{}.tmp.m4a",
        std::process::id(),
        seq
    ));
    if let Err(err) = run_ffmpeg_audio_only_m4a(file_path, &tmp_path, audio_track) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if !is_valid_cached_track(&tmp_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err((StatusCode::BAD_REQUEST, "Unable to select requested audio track"));
    }
    if std::fs::rename(&tmp_path, &cached).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed finalizing audio cache",
        ));
    }
    Ok(cached)
}

fn ensure_audio_track_mp4_sync(
    uploads_dir: &Path,
    file_path: &Path,
    audio_track: usize,
) -> Result<PathBuf, (StatusCode, &'static str)> {
    ensure_audio_track_mp4_with_runner(uploads_dir, file_path, audio_track, run_ffmpeg_audio_remux)
}

/// Maximum size for a single uploaded media file (16 GiB, matching Python).
pub const MAX_MEDIA_UPLOAD_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// Streams uploaded multipart media files chunk-by-chunk to disk (`POST /api/media/upload`).
pub async fn upload_media(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Response {
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    if tokio::fs::create_dir_all(&uploads_dir).await.is_err() {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Upload directory unavailable");
    }

    let mut uploaded = Vec::new();
    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(_) => return json_error(StatusCode::BAD_REQUEST, "Malformed multipart upload"),
        };
        let Some(raw_name) = field
            .file_name()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let clean_name = match safe_filename(&raw_name) {
            Ok(n) => n,
            Err(status) => return json_error(status, "Invalid upload filename"),
        };
        let dest_path = match safe_resolve(&uploads_dir, &clean_name) {
            Ok(p) => p,
            Err(status) => return json_error(status, "Invalid upload path"),
        };

        let seq = UPLOAD_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = uploads_dir.join(format!(".upload.{}.{}.tmp", std::process::id(), seq));
        let mut out_file = match tokio::fs::File::create(&tmp_path).await {
            Ok(f) => f,
            Err(_) => {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed creating upload file")
            }
        };

        let mut write_failed = false;
        let mut too_large = false;
        let mut total_bytes: u64 = 0;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    total_bytes = total_bytes.saturating_add(chunk.len() as u64);
                    if total_bytes > MAX_MEDIA_UPLOAD_BYTES {
                        too_large = true;
                        break;
                    }
                    if out_file.write_all(&chunk).await.is_err() {
                        write_failed = true;
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    write_failed = true;
                    break;
                }
            }
        }
        if too_large {
            drop(out_file);
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_error(StatusCode::PAYLOAD_TOO_LARGE, "Media upload exceeds size limit");
        }
        if write_failed || out_file.flush().await.is_err() {
            drop(out_file);
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed saving uploaded media");
        }
        drop(out_file);

        if tokio::fs::rename(&tmp_path, &dest_path).await.is_err() {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed finalizing uploaded media");
        }

        uploaded.push(json!({
            "filename": clean_name,
            "url": format!("/uploads/{clean_name}"),
        }));
    }

    if !uploaded.is_empty() {
        state.emit_event("media.uploaded", json!({ "count": uploaded.len() }));
    }
    Json(json!({ "files": uploaded })).into_response()
}

/// Lists categorized media items from `uploads` (`GET /api/media/list`).
pub async fn list_media(State(state): State<AppState>) -> Response {
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };

    let payload = tokio::task::spawn_blocking(move || {
        let mut video = Vec::new();
        let mut audio = Vec::new();
        let mut image = Vec::new();

        let Ok(read_dir) = std::fs::read_dir(&uploads_dir) else {
            return json!({ "video": video, "audio": audio, "image": image });
        };

        let mut entries: Vec<(String, PathBuf, std::fs::Metadata)> = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if let Ok(meta) = item.metadata() {
                if meta.is_file() {
                    entries.push((name, path, meta));
                }
            }
        }
        entries.sort_by_key(|a| a.0.to_ascii_lowercase());

        let ffprobe_bin = locate_binary("ffprobe");

        for (name, path, meta) in entries {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64());
            let resolved_str = std::fs::canonicalize(&path)
                .unwrap_or_else(|_| path.clone())
                .to_string_lossy()
                .into_owned();

            let mut info = serde_json::Map::new();
            info.insert("name".to_string(), json!(name));
            info.insert("size".to_string(), json!(meta.len()));
            if let Some(m) = modified {
                info.insert("modified".to_string(), json!(m));
            }
            info.insert("path".to_string(), json!(resolved_str));

            if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
                if let Some(ref probe) = ffprobe_bin {
                    if let Value::Object(extra) = probe_video_meta_sync(probe, &path) {
                        for (k, v) in extra {
                            info.insert(k, v);
                        }
                    }
                }
                video.push(Value::Object(info));
            } else if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
                if let Some(ref probe) = ffprobe_bin {
                    if let Some(dur) = probe_duration_sync(probe, &path) {
                        info.insert("duration".to_string(), json!(dur));
                    }
                }
                audio.push(Value::Object(info));
            } else if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
                image.push(Value::Object(info));
            }
        }

        json!({ "video": video, "audio": audio, "image": image })
    })
    .await
    .unwrap_or_else(|_| json!({ "video": [], "audio": [], "image": [] }));

    Json(payload).into_response()
}

/// Extracts and streams only one embedded audio track (`.m4a`) from an uploaded file
/// (`GET /api/media/audio-stream/{filename}?track=N`). Fast even on 10GB MKVs.
pub async fn stream_media_audio_only(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(filename): AxumPath<String>,
    Query(query): Query<ServeMediaQuery>,
    Query(audio_q): Query<AudioStreamQuery>,
) -> Response {
    if !state.is_lan_full_access() {
        let is_loopback =
            matches!(connect_info, Some(Extension(ConnectInfo(addr))) if addr.ip().is_loopback());
        if !is_loopback {
            let vtok = extract_viewer_token_with_query(&headers, query.ptk.as_deref());
            if !state.inner.parties.is_file_authorized_for_remote(
                &filename,
                vtok.as_deref(),
                query.party.as_deref(),
            ) {
                return json_error(StatusCode::FORBIDDEN, "Unauthorized stream access");
            }
        }
    }
    let clean_name = match safe_filename(&filename) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid filename"),
    };
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let file_path = match safe_resolve(&uploads_dir, &clean_name) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid media path"),
    };
    if !tokio::fs::metadata(&file_path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    }
    let track_idx = audio_q.track.unwrap_or(0);
    let start_sec = audio_q.t.unwrap_or(0.0);
    if audio_q.live == Some(1) || start_sec > 0.05 {
        return stream_live_audio_mp3_response(&file_path, track_idx, start_sec);
    }
    let m4a = match tokio::task::spawn_blocking(move || {
        ensure_audio_only_m4a_sync(&uploads_dir, &file_path, track_idx)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err((st, msg))) => return json_error(st, msg),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Audio track worker failed"),
    };
    serve_path_with_ranges(&m4a, "audio/mp4", &headers).await
}

/// Extracts and streams only one embedded audio track (`.m4a`) from an indexed local item
/// (`GET /api/media/local-audio-stream/{item_id}?track=N`).
pub async fn stream_local_audio_only(
    State(state): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
    Query(query): Query<AudioStreamQuery>,
    headers: HeaderMap,
) -> Response {
    if !is_valid_local_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    let entry = state
        .inner
        .local_fs_items
        .read()
        .ok()
        .and_then(|g| g.get(&item_id).cloned());
    let Some((file_path, _)) = entry.filter(|(p, _)| p.is_file()) else {
        return json_error(StatusCode::NOT_FOUND, "Local media item not indexed");
    };
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let track_idx = query.track.unwrap_or(0);
    let start_sec = query.t.unwrap_or(0.0);
    if query.live == Some(1) || start_sec > 0.05 {
        return stream_live_audio_mp3_response(&file_path, track_idx, start_sec);
    }
    let m4a = match tokio::task::spawn_blocking(move || {
        ensure_audio_only_m4a_sync(&uploads_dir, &file_path, track_idx)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err((st, msg))) => return json_error(st, msg),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Audio track worker failed"),
    };
    serve_path_with_ranges(&m4a, "audio/mp4", &headers).await
}

/// Streams a media file with HTTP `206` byte-range seek and LAN privacy enforcement (`GET /uploads/{filename}`).
pub async fn serve_media(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(filename): AxumPath<String>,
    Query(query): Query<ServeMediaQuery>,
) -> Response {
    if !state.is_lan_full_access() {
        let is_loopback =
            matches!(connect_info, Some(Extension(ConnectInfo(addr))) if addr.ip().is_loopback());
        if !is_loopback {
            let vtok = extract_viewer_token_with_query(&headers, query.ptk.as_deref());
            if !state.inner.parties.is_file_authorized_for_remote(
                &filename,
                vtok.as_deref(),
                query.party.as_deref(),
            ) {
                return json_error(StatusCode::FORBIDDEN, "Unauthorized stream access");
            }
        }
    }

    let clean_name = match safe_filename(&filename) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid filename"),
    };
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let file_path = match safe_resolve(&uploads_dir, &clean_name) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid media path"),
    };
    if !tokio::fs::metadata(&file_path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    }

    let track_idx = query.audio_track.or(query.a).unwrap_or(0);
    let force_downmix = query.downmix.unwrap_or(0) != 0;
    let (serve_path, media_type) = if force_downmix || track_idx > 0 {
        let uploads_c = uploads_dir.clone();
        let src_c = file_path.clone();
        match tokio::task::spawn_blocking(move || {
            ensure_audio_track_mp4_sync(&uploads_c, &src_c, track_idx)
        })
        .await
        {
            Ok(Ok(cached)) => (cached, "video/mp4"),
            Ok(Err((status, msg))) => return json_error(status, msg),
            Err(_) => {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Audio track remux failed")
            }
        }
    } else {
        let mime = media_mime_type(&file_path);
        (file_path, mime)
    };

    let mut file = match tokio::fs::File::open(&serve_path).await {
        Ok(f) => f,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };
    let file_size = match file.metadata().await {
        Ok(m) if m.is_file() => m.len(),
        _ => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };

    match parse_byte_range(&headers, file_size) {
        RangeDecision::Unsatisfiable => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{file_size}"))],
            Json(json!({ "detail": "Requested range not satisfiable" })),
        )
            .into_response(),
        RangeDecision::Partial { start, end } => {
            if file.seek(SeekFrom::Start(start)).await.is_err() {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "File seek failed");
            }
            let content_length = end - start + 1;
            let stream = ReaderStream::with_capacity(file.take(content_length), STREAM_CHUNK_BYTES);
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    (header::CONTENT_RANGE, format!("bytes {start}-{end}/{file_size}")),
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                    (header::CONTENT_LENGTH, content_length.to_string()),
                    (header::CONTENT_TYPE, media_type.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                ],
                Body::from_stream(stream),
            )
                .into_response()
        }
        RangeDecision::Full => {
            let stream = ReaderStream::with_capacity(file, STREAM_CHUNK_BYTES);
            (
                StatusCode::OK,
                [
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                    (header::CONTENT_LENGTH, file_size.to_string()),
                    (header::CONTENT_TYPE, media_type.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                ],
                Body::from_stream(stream),
            )
                .into_response()
        }
    }
}

/// Platform hook providing device `MediaStore` folder listing and detached read-only FDs.
#[derive(Clone)]
pub struct LocalMediaHook {
    pub list_folders: Arc<dyn Fn() -> String + Send + Sync>,
    pub list_items: Arc<dyn Fn(&str) -> String + Send + Sync>,
    pub open_fd: Arc<dyn Fn(&str) -> i32 + Send + Sync>,
    pub request_permission: Arc<dyn Fn() + Send + Sync>,
    pub list_sidecars: Arc<dyn Fn(&str) -> String + Send + Sync>,
    pub get_thumb: Arc<dyn Fn(&str) -> Vec<u8> + Send + Sync>,
    pub set_favorite: Arc<dyn Fn(&str, bool) -> String + Send + Sync>,
    pub system_trash_list: Arc<dyn Fn() -> String + Send + Sync>,
    pub system_trash_action: Arc<dyn Fn(&str, &str) -> String + Send + Sync>,
    pub notify_paths: Arc<dyn Fn(&str) -> String + Send + Sync>,
}

/// Asks the platform media scanner (if any) to refresh MediaStore rows for changed paths.
pub(crate) fn notify_local_media_scanner(state: &crate::system::AppState, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        return;
    };
    let cleaned: Vec<&str> = paths
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if cleaned.is_empty() {
        return;
    }
    if let Ok(payload) = serde_json::to_string(&cleaned) {
        let _ = (hook.notify_paths)(&payload);
    }
}

fn is_mediastore_item_id(id: &str) -> bool {
    is_valid_local_item_id(id)
        && (id.starts_with("v_") || id.starts_with("a_") || id.starts_with("i_"))
}

fn is_valid_local_folder_id(id: &str) -> bool {
    let Some((prefix, rest)) = id.split_once('_') else {
        return false;
    };
    if prefix == "d" {
        return rest.len() == 16 && rest.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if prefix != "v" && prefix != "a" && prefix != "i" {
        return false;
    }
    let digits = rest.strip_prefix('-').unwrap_or(rest);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_local_item_id(id: &str) -> bool {
    let Some((prefix, rest)) = id.split_once('_') else {
        return false;
    };
    if prefix == "f" {
        return rest.len() == 16 && rest.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if prefix != "v" && prefix != "a" && prefix != "i" {
        return false;
    }
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

fn sanitize_local_media_mime(item_id: &str, raw: Option<&str>) -> &'static str {
    if let Some(m) = raw {
        let lower = m.trim().to_ascii_lowercase();
        match lower.as_str() {
            "video/mp4" => return "video/mp4",
            "video/x-matroska" => return "video/x-matroska",
            "video/webm" => return "video/webm",
            "video/quicktime" => return "video/quicktime",
            "video/x-msvideo" => return "video/x-msvideo",
            "video/3gpp" => return "video/3gpp",
            "audio/mpeg" => return "audio/mpeg",
            "audio/mp4" => return "audio/mp4",
            "audio/x-m4a" => return "audio/mp4",
            "audio/flac" => return "audio/flac",
            "audio/ogg" => return "audio/ogg",
            "audio/wav" | "audio/x-wav" => return "audio/wav",
            "audio/aac" => return "audio/aac",
            "image/jpeg" | "image/jpg" => return "image/jpeg",
            "image/png" => return "image/png",
            "image/gif" => return "image/gif",
            "image/webp" => return "image/webp",
            "image/heic" => return "image/heic",
            "image/heif" => return "image/heif",
            "image/bmp" => return "image/bmp",
            "image/avif" => return "image/avif",
            _ => {}
        }
    }
    if item_id.starts_with("a_") {
        "audio/mpeg"
    } else if item_id.starts_with("i_") {
        "image/jpeg"
    } else {
        "video/mp4"
    }
}

fn local_fs_token(prefix: &str, path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("{prefix}_{}", &digest[..16])
}

fn classify_local_fs_category(path: &Path) -> Option<&'static str> {
    let ext = path.extension().and_then(|s| s.to_str())?.to_ascii_lowercase();
    if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some("video")
    } else if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        Some("audio")
    } else if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Some("image")
    } else {
        None
    }
}

fn local_fs_scan_roots(state: &AppState) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let h = PathBuf::from(home);
        for sub in ["Videos", "Music"] {
            let p = h.join(sub);
            if p.is_dir() {
                candidates.push(p);
            }
        }
    }
    if let Ok(settings) = state.inner.settings.read() {
        for raw in &settings.local_media_roots {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_dir() {
                    candidates.push(p);
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for c in candidates {
        let resolved = std::fs::canonicalize(&c).unwrap_or(c);
        if seen.insert(resolved.clone()) {
            out.push(resolved);
        }
    }
    out
}

fn scan_local_fs_folders(state: &AppState) -> Value {
    const MAX_DEPTH: usize = 4;
    const MAX_FILES: usize = 5000;
    const SKIP: &[&str] = &[".git", ".venv", "node_modules", "__pycache__", ".cache", "target"];

    let roots = local_fs_scan_roots(state);
    let mut folder_paths: HashMap<String, PathBuf> = HashMap::new();
    let mut folder_acc: HashMap<String, (String, usize, u64, &'static str)> = HashMap::new();
    let mut count = 0usize;

    for root in roots {
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            if count >= MAX_FILES {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if count >= MAX_FILES {
                    break;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || SKIP.contains(&name.as_str()) {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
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
                let Some(cat) = classify_local_fs_category(&path) else {
                    continue;
                };
                if cat == "image" {
                    continue;
                }
                count += 1;
                let fid = local_fs_token("d", &dir);
                folder_paths.insert(fid.clone(), dir.clone());
                let size = meta.len();
                let fname = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| dir.to_string_lossy().to_string());
                let slot = folder_acc.entry(fid).or_insert((fname, 0, 0, cat));
                slot.1 += 1;
                slot.2 = slot.2.saturating_add(size);
                if cat == "video" {
                    slot.3 = "video";
                }
            }
        }
    }

    if let Ok(mut guard) = state.inner.local_fs_folders.write() {
        *guard = folder_paths;
    }
    let mut folders: Vec<Value> = folder_acc
        .into_iter()
        .map(|(id, (name, cnt, total_size, kind))| {
            json!({
                "id": id,
                "name": name,
                "count": cnt,
                "total_size": total_size,
                "kind": kind,
            })
        })
        .collect();
    folders.sort_by(|a, b| {
        let an = a["name"].as_str().unwrap_or("").to_ascii_lowercase();
        let bn = b["name"].as_str().unwrap_or("").to_ascii_lowercase();
        an.cmp(&bn)
    });
    json!({
        "supported": true,
        "permission_required": false,
        "folders": folders,
    })
}

/// Registers an explicit local media file path in `local_fs_items` for direct Open With launch.
pub(crate) fn register_direct_local_file_in_state(
    state: &AppState,
    raw_path: &str,
) -> Option<(String, String)> {
    let cleaned = raw_path.trim().trim_matches('"');
    if cleaned.is_empty() {
        return None;
    }
    let candidate = Path::new(cleaned);
    if !candidate.is_file() {
        return None;
    }
    classify_local_fs_category(candidate)?;
    let resolved = std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    let mime = media_mime_type(&resolved);
    let item_id = local_fs_token("f", &resolved);
    let name = resolved
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "media".to_string());
    if let Ok(mut guard) = state.inner.local_fs_items.write() {
        guard.insert(item_id.clone(), (resolved, mime));
    }
    Some((item_id, name))
}

/// Lists device local media folders (`GET /api/media/local-folders`). Loopback-only via middleware.
pub async fn list_local_folders(State(state): State<AppState>) -> Response {
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        let st = state.clone();
        let res = tokio::task::spawn_blocking(move || scan_local_fs_folders(&st))
            .await
            .unwrap_or_else(|_| json!({ "supported": false, "permission_required": false, "folders": [] }));
        return Json(res).into_response();
    };
    let raw = tokio::task::spawn_blocking(move || (hook.list_folders)())
        .await
        .unwrap_or_default();
    match serde_json::from_str::<Value>(&raw) {
        Ok(val) => Json(val).into_response(),
        Err(_) => Json(json!({
            "supported": false,
            "permission_required": false,
            "folders": []
        }))
        .into_response(),
    }
}

/// Persists a user-chosen local folder root (`POST /api/media/local-folders/add-root`).
pub async fn add_local_media_root(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let raw_path = payload
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw_path.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Selected folder does not exist");
    }
    let target = Path::new(raw_path);
    if !target.is_dir() {
        return json_error(StatusCode::BAD_REQUEST, "Selected folder does not exist");
    }
    let resolved = std::fs::canonicalize(target)
        .unwrap_or_else(|_| target.to_path_buf())
        .to_string_lossy()
        .to_string();
    let config_home = state
        .inner
        .dirs
        .read()
        .ok()
        .map(|d| d.config_home.clone());
    if let Ok(mut settings) = state.inner.settings.write() {
        if !settings.local_media_roots.contains(&resolved) {
            settings.local_media_roots.push(resolved);
            if let Some(ch) = config_home {
                let _ = crate::config::save_settings(&ch, &settings);
            }
        }
    }
    list_local_folders(State(state)).await
}

/// Serves a cached JPEG thumbnail for one local MediaStore video/image item (`GET /api/media/local-thumb/{item_id}`).
pub async fn get_local_media_thumb(
    State(state): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
) -> Response {
    if !is_valid_local_item_id(&item_id)
        || !(item_id.starts_with("v_") || item_id.starts_with("i_") || item_id.starts_with("a_"))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let id_c = item_id.clone();
    let bytes = tokio::task::spawn_blocking(move || (hook.get_thumb)(&id_c))
        .await
        .unwrap_or_default();
    if bytes.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "public, max-age=86400")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Lists items inside one validated local media folder (`GET /api/media/local-folders/{folder_id}`).
pub async fn list_local_folder_items(
    State(state): State<AppState>,
    AxumPath(folder_id): AxumPath<String>,
) -> Response {
    if !is_valid_local_folder_id(&folder_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid folder id");
    }
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        let folder_path = state
            .inner
            .local_fs_folders
            .read()
            .ok()
            .and_then(|g| g.get(&folder_id).cloned());
        let Some(folder_path) = folder_path.filter(|p| p.is_dir()) else {
            return json_error(StatusCode::NOT_FOUND, "Folder not found");
        };
        let mut items = Vec::new();
        let mut new_map: HashMap<String, (PathBuf, &'static str)> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&folder_path) {
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort_by(|a, b| {
                a.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase())
            });
            for entry in paths {
                let name = entry
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if name.starts_with('.') || !entry.is_file() {
                    continue;
                }
                let Some(cat) = classify_local_fs_category(&entry) else {
                    continue;
                };
                if cat == "image" {
                    continue;
                }
                let Ok(meta) = std::fs::metadata(&entry) else {
                    continue;
                };
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64());
                let mime = media_mime_type(&entry);
                let item_id = local_fs_token("f", &entry);
                new_map.insert(item_id.clone(), (entry, mime));
                items.push(json!({
                    "id": item_id,
                    "name": name,
                    "size": meta.len(),
                    "category": cat,
                    "mime": mime,
                    "modified": modified,
                    "url": format!("/api/media/local-stream/{item_id}"),
                }));
            }
        }
        if let Ok(mut guard) = state.inner.local_fs_items.write() {
            if guard.len() > 10_000 {
                guard.clear();
            }
            guard.extend(new_map);
        }
        let folder_name = folder_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| folder_path.to_string_lossy().to_string());
        return Json(json!({
            "folder_id": folder_id,
            "folder_name": folder_name,
            "favorite_supported": false,
            "items": items,
        }))
        .into_response();
    };
    let fid = folder_id.clone();
    let raw = tokio::task::spawn_blocking(move || (hook.list_items)(&fid))
        .await
        .unwrap_or_default();
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return Json(json!({
            "folder_id": folder_id,
            "folder_name": "",
            "favorite_supported": false,
            "items": []
        }))
        .into_response();
    };
    if let Some(items) = val.get("items").and_then(|v| v.as_array()) {
        if let Ok(mut cache) = state.inner.local_media_mimes.write() {
            if cache.len() > 8_000 {
                cache.clear();
            }
            for item in items {
                if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                    let mime = sanitize_local_media_mime(
                        id,
                        item.get("mime").and_then(|v| v.as_str()),
                    );
                    cache.insert(id.to_string(), mime.to_string());
                }
            }
        }
    }
    Json(val).into_response()
}

/// Triggers the Android runtime media permission prompt (`POST /api/media/local-folders/request-permission`).
pub async fn request_local_media_permission(State(state): State<AppState>) -> Response {
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        return Json(json!({ "supported": false, "requested": false })).into_response();
    };
    (hook.request_permission)();
    Json(json!({ "supported": true, "requested": true })).into_response()
}

/// Persists a MediaStore favourite flag for one local item (`POST /api/media/local-favorite`).
pub async fn set_local_favorite(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let item_id = payload
        .get("item_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let favorite = payload
        .get("favorite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_mediastore_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        return Json(json!({
            "ok": true,
            "favorite": favorite,
            "supported": false,
            "confirmation_required": false,
        }))
        .into_response();
    };
    let raw = tokio::task::spawn_blocking(move || (hook.set_favorite)(&item_id, favorite))
        .await
        .unwrap_or_default();
    match serde_json::from_str::<Value>(&raw) {
        Ok(val) => Json(val).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Favourite update failed"),
    }
}

/// Lists Android "Recently deleted" MediaStore items (`GET /api/media/system-trash`).
pub async fn list_system_trash(State(state): State<AppState>) -> Response {
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        return Json(json!({ "supported": false, "items": [] })).into_response();
    };
    let raw = tokio::task::spawn_blocking(move || (hook.system_trash_list)())
        .await
        .unwrap_or_default();
    match serde_json::from_str::<Value>(&raw) {
        Ok(val) => Json(val).into_response(),
        Err(_) => Json(json!({ "supported": true, "items": [] })).into_response(),
    }
}

async fn run_local_trash_action(state: &AppState, action: &str, ids: Vec<String>) -> Response {
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        return Json(json!({
            "ok": false,
            "supported": false,
            "confirmation_required": false,
            "error": "Device Trash is only available on Android",
        }))
        .into_response();
    };
    let action = action.to_string();
    let ids_json = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_string());
    let raw = tokio::task::spawn_blocking(move || (hook.system_trash_action)(&action, &ids_json))
        .await
        .unwrap_or_default();
    match serde_json::from_str::<Value>(&raw) {
        Ok(val) => Json(val).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Trash request failed"),
    }
}

/// Restores one Android system-trashed item (`POST /api/media/system-trash/restore`).
pub async fn restore_system_trash(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let item_id = payload
        .get("item_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !is_mediastore_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    run_local_trash_action(&state, "restore", vec![item_id]).await
}

/// Trashes local MediaStore items via Android's MediaStore request (`POST /api/media/local-trash`).
pub async fn trash_local_media(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let ids: Vec<String> = payload
        .get("item_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| is_mediastore_item_id(s))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "No valid media items selected");
    }
    if ids.len() > 100 {
        return json_error(StatusCode::BAD_REQUEST, "Too many media items");
    }
    run_local_trash_action(&state, "trash", ids).await
}

/// Returns metadata for one indexed local media item (`GET /api/media/local-item/{item_id}`).
pub async fn get_local_media_item(
    State(state): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
) -> Response {
    if !is_valid_local_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    let entry = state
        .inner
        .local_fs_items
        .read()
        .ok()
        .and_then(|g| g.get(&item_id).cloned());
    let Some((file_path, mime)) = entry.filter(|(p, _)| p.is_file()) else {
        return json_error(StatusCode::NOT_FOUND, "Local media item not indexed");
    };
    let Ok(meta) = std::fs::metadata(&file_path) else {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64());
    let cat = classify_local_fs_category(&file_path).unwrap_or("video");
    let name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    Json(json!({
        "id": item_id,
        "name": name,
        "size": meta.len(),
        "category": cat,
        "mime": mime,
        "modified": modified,
        "url": format!("/api/media/local-stream/{item_id}"),
    }))
    .into_response()
}

/// Probes embedded audio tracks for one indexed local item (`GET /api/media/local-tracks/{item_id}`).
pub async fn get_local_media_tracks(
    State(state): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
) -> Response {
    if !is_valid_local_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    let entry = state
        .inner
        .local_fs_items
        .read()
        .ok()
        .and_then(|g| g.get(&item_id).cloned());
    if let Some((file_path, _)) = entry.filter(|(p, _)| p.is_file()) {
        let fp_sub = file_path.clone();
        let (tracks, subtitles) = tokio::task::spawn_blocking(move || {
            (probe_audio_tracks_sync(&file_path), probe_subtitle_tracks_sync(&fp_sub))
        })
        .await
        .unwrap_or_default();
        return Json(json!({ "item_id": item_id, "tracks": tracks, "subtitles": subtitles })).into_response();
    }
    #[cfg(unix)]
    {
        let hook = state
            .inner
            .local_media_hook
            .read()
            .ok()
            .and_then(|g| g.clone());
        if let Some(hook) = hook {
            let iid = item_id.clone();
            let hook_open = hook.clone();
            if let Ok(fd) = tokio::task::spawn_blocking(move || (hook_open.open_fd)(&iid)).await {
                if fd >= 0 {
                    use std::os::unix::io::FromRawFd;
                    let iid_sidecars = item_id.clone();
                    let hook_sidecars = hook.clone();
                    let (tracks, subtitles) = tokio::task::spawn_blocking(move || {
                        let mut std_file = unsafe { std::fs::File::from_raw_fd(fd) };
                        let (tracks, mut subtitles) = probe_tracks_from_file_fallback(&mut std_file);
                        let raw = (hook_sidecars.list_sidecars)(&iid_sidecars);
                        let (media_name, candidates) = parse_hook_sidecar_payload(&raw);
                        if !media_name.is_empty() {
                            append_hook_sidecar_tracks(&media_name, candidates, &mut subtitles);
                        }
                        (tracks, subtitles)
                    })
                    .await
                    .unwrap_or_default();
                    return Json(json!({ "item_id": item_id, "tracks": tracks, "subtitles": subtitles })).into_response();
                }
            }
        }
    }
    json_error(StatusCode::NOT_FOUND, "Local media item not indexed")
}

/// Extracts an embedded subtitle stream as WebVTT (`GET /api/media/local-subtitles/{item_id}?track=0`).
pub async fn get_local_media_subtitles(
    State(state): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
    Query(query): Query<SubtitleTrackQuery>,
) -> Response {
    if !is_valid_local_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    let entry = state
        .inner
        .local_fs_items
        .read()
        .ok()
        .and_then(|g| g.get(&item_id).cloned());
    let sub_idx = query.track.unwrap_or(0);
    if let Some((file_path, _)) = entry.filter(|(p, _)| p.is_file()) {
        return match tokio::task::spawn_blocking(move || extract_subtitle_webvtt_sync(&file_path, sub_idx)).await {
            Ok(Ok(vtt)) => ([(header::CONTENT_TYPE, "text/vtt; charset=utf-8")], vtt).into_response(),
            Ok(Err((st, msg))) => json_error(st, msg),
            Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Subtitle extraction failed"),
        };
    }
    #[cfg(unix)]
    {
        if is_valid_hook_media_item_id(&item_id) {
            let hook = state
                .inner
                .local_media_hook
                .read()
                .ok()
                .and_then(|g| g.clone());
            if let Some(hook) = hook {
                let iid = item_id.clone();
                return match tokio::task::spawn_blocking(move || {
                    extract_hook_subtitle_webvtt_sync(&hook, &iid, sub_idx)
                })
                .await
                {
                    Ok(Ok(vtt)) => ([(header::CONTENT_TYPE, "text/vtt; charset=utf-8")], vtt).into_response(),
                    Ok(Err((st, msg))) => json_error(st, msg),
                    Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Subtitle extraction failed"),
                };
            }
        }
    }
    json_error(StatusCode::NOT_FOUND, "Local media item not indexed")
}

pub(crate) async fn serve_path_with_ranges(
    serve_path: &Path,
    media_type: &str,
    headers: &HeaderMap,
) -> Response {
    let mut file = match tokio::fs::File::open(serve_path).await {
        Ok(f) => f,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };
    let file_size = match file.metadata().await {
        Ok(m) if m.is_file() => m.len(),
        _ => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };
    match parse_byte_range(headers, file_size) {
        RangeDecision::Unsatisfiable => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{file_size}"))],
            Json(json!({ "detail": "Requested range not satisfiable" })),
        )
            .into_response(),
        RangeDecision::Partial { start, end } => {
            if file.seek(SeekFrom::Start(start)).await.is_err() {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Seek failed");
            }
            let len = end - start + 1;
            let limited = file.take(len);
            let stream = ReaderStream::with_capacity(limited, STREAM_CHUNK_BYTES);
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    (header::CONTENT_RANGE, format!("bytes {start}-{end}/{file_size}")),
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                    (header::CONTENT_LENGTH, len.to_string()),
                    (header::CONTENT_TYPE, media_type.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                ],
                Body::from_stream(stream),
            )
                .into_response()
        }
        RangeDecision::Full => {
            let stream = ReaderStream::with_capacity(file, STREAM_CHUNK_BYTES);
            (
                StatusCode::OK,
                [
                    (header::ACCEPT_RANGES, "bytes".to_string()),
                    (header::CONTENT_LENGTH, file_size.to_string()),
                    (header::CONTENT_TYPE, media_type.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                ],
                Body::from_stream(stream),
            )
                .into_response()
        }
    }
}

/// Streams a local media item (Android MediaStore FD or desktop filesystem) with HTTP 206 ranges
/// (`GET /api/media/local-stream/{item_id}`). Loopback-only via middleware.
pub async fn stream_local_media(
    State(state): State<AppState>,
    AxumPath(item_id): AxumPath<String>,
    Query(query): Query<ServeMediaQuery>,
    headers: HeaderMap,
) -> Response {
    if !is_valid_local_item_id(&item_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media item id");
    }
    let hook = state
        .inner
        .local_media_hook
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(hook) = hook else {
        let entry = state
            .inner
            .local_fs_items
            .read()
            .ok()
            .and_then(|g| g.get(&item_id).cloned());
        let Some((file_path, mime)) = entry.filter(|(p, _)| p.is_file()) else {
            return json_error(StatusCode::NOT_FOUND, "Local media item not indexed");
        };
        let track_idx = query.audio_track.or(query.a).unwrap_or(0);
        let force_downmix = query.downmix.unwrap_or(0) != 0;
        if force_downmix || track_idx > 0 {
            let uploads_dir = match state.inner.dirs.read() {
                Ok(d) => d.uploads.clone(),
                Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Server state error"),
            };
            let remuxed = match tokio::task::spawn_blocking(move || {
                ensure_audio_track_mp4_sync(&uploads_dir, &file_path, track_idx)
            })
            .await
            {
                Ok(Ok(p)) => p,
                Ok(Err((st, msg))) => return json_error(st, msg),
                Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Audio track worker failed"),
            };
            return serve_path_with_ranges(&remuxed, "video/mp4", &headers).await;
        }
        return serve_path_with_ranges(&file_path, mime, &headers).await;
    };
    let iid = item_id.clone();
    let fd = match tokio::task::spawn_blocking(move || (hook.open_fd)(&iid)).await {
        Ok(fd) if fd >= 0 => fd,
        _ => return json_error(StatusCode::NOT_FOUND, "Local media item not accessible"),
    };

    #[cfg(unix)]
    let mut file = {
        use std::os::unix::io::FromRawFd;
        // SAFETY: Kotlin ContentResolver.openFileDescriptor().detachFd() transfers sole FD ownership to Rust.
        let std_file = unsafe { std::fs::File::from_raw_fd(fd) };
        tokio::fs::File::from_std(std_file)
    };
    #[cfg(not(unix))]
    {
        let _ = fd;
        return json_error(StatusCode::NOT_IMPLEMENTED, "FD streaming requires Android/Unix");
    }

    #[cfg(unix)]
    {
        let file_size = match file.metadata().await {
            Ok(m) => m.len(),
            Err(_) => return json_error(StatusCode::NOT_FOUND, "Local media metadata unavailable"),
        };
        let cached_mime = state
            .inner
            .local_media_mimes
            .read()
            .ok()
            .and_then(|c| c.get(&item_id).cloned());
        let media_type = sanitize_local_media_mime(&item_id, cached_mime.as_deref());
        match parse_byte_range(&headers, file_size) {
            RangeDecision::Unsatisfiable => (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{file_size}"))],
                Json(json!({ "detail": "Requested range not satisfiable" })),
            )
                .into_response(),
            RangeDecision::Partial { start, end } => {
                if file.seek(SeekFrom::Start(start)).await.is_err() {
                    return json_error(StatusCode::INTERNAL_SERVER_ERROR, "File seek failed");
                }
                let content_length = end - start + 1;
                let stream = ReaderStream::with_capacity(file.take(content_length), STREAM_CHUNK_BYTES);
                (
                    StatusCode::PARTIAL_CONTENT,
                    [
                        (header::CONTENT_RANGE, format!("bytes {start}-{end}/{file_size}")),
                        (header::ACCEPT_RANGES, "bytes".to_string()),
                        (header::CONTENT_LENGTH, content_length.to_string()),
                        (header::CONTENT_TYPE, media_type.to_string()),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                    ],
                    Body::from_stream(stream),
                )
                    .into_response()
            }
            RangeDecision::Full => {
                let stream = ReaderStream::with_capacity(file, STREAM_CHUNK_BYTES);
                (
                    StatusCode::OK,
                    [
                        (header::ACCEPT_RANGES, "bytes".to_string()),
                        (header::CONTENT_LENGTH, file_size.to_string()),
                        (header::CONTENT_TYPE, media_type.to_string()),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                    ],
                    Body::from_stream(stream),
                )
                    .into_response()
            }
        }
    }
}

/// Deletes a media file from `uploads` (`DELETE /api/media/delete/{filename}`).
pub async fn delete_media(
    State(state): State<AppState>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    let clean_name = match safe_filename(&filename) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid filename"),
    };
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let file_path = match safe_resolve(&uploads_dir, &clean_name) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid media path"),
    };
    if !tokio::fs::metadata(&file_path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    }
    if tokio::fs::remove_file(&file_path).await.is_err() {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed deleting file");
    }
    let _ = state.inner.parties.disable_normal(&clean_name);
    state.emit_event("media.deleted", json!({ "filename": clean_name }));
    Json(json!({ "success": true, "filename": clean_name })).into_response()
}

/// Renames a media file inside `uploads` (`POST /api/media/rename/{old_name}`).
pub async fn rename_media(
    State(state): State<AppState>,
    AxumPath(old_name): AxumPath<String>,
    req: Request,
) -> Response {
    let fields = match extract_form_fields(&state, req).await {
        Ok(m) => m,
        Err(status) => return json_error(status, "Invalid form payload"),
    };
    let Some(new_name_raw) = fields.get("new_name") else {
        return json_error(StatusCode::BAD_REQUEST, "Missing new_name");
    };
    let clean_old = match safe_filename(&old_name) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid old filename"),
    };
    let clean_new = match safe_filename(new_name_raw) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid new filename"),
    };

    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let old_path = match safe_resolve(&uploads_dir, &clean_old) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid source path"),
    };
    if !tokio::fs::metadata(&old_path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    }
    let new_path = match safe_resolve(&uploads_dir, &clean_new) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid destination path"),
    };
    if tokio::fs::metadata(&new_path).await.is_ok() {
        return json_error(StatusCode::BAD_REQUEST, "A file with that name already exists");
    }
    if tokio::fs::rename(&old_path, &new_path).await.is_err() {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed renaming file");
    }
    let _ = state.inner.parties.disable_normal(&clean_old);

    state.emit_event(
        "media.renamed",
        json!({ "old_name": clean_old, "new_name": clean_new }),
    );
    Json(json!({
        "success": true,
        "old_name": clean_old,
        "new_name": clean_new,
    }))
    .into_response()
}

/// Probes audio stream tracks via `ffprobe` if installed (`GET /api/media/tracks/{filename}`).
pub async fn get_media_tracks(
    State(state): State<AppState>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    let clean_name = match safe_filename(&filename) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid filename"),
    };
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let file_path = match safe_resolve(&uploads_dir, &clean_name) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid media path"),
    };
    if !tokio::fs::metadata(&file_path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    }

    let fp_sub = file_path.clone();
    let (tracks, subtitles) = tokio::task::spawn_blocking(move || {
        (probe_audio_tracks_sync(&file_path), probe_subtitle_tracks_sync(&fp_sub))
    })
    .await
    .unwrap_or_default();

    Json(json!({
        "filename": clean_name,
        "tracks": tracks,
        "subtitles": subtitles,
    }))
    .into_response()
}

/// Extracts an embedded subtitle stream as WebVTT (`GET /api/media/subtitles/{filename}?track=0`).
pub async fn get_media_subtitles(
    State(state): State<AppState>,
    AxumPath(filename): AxumPath<String>,
    Query(query): Query<SubtitleTrackQuery>,
) -> Response {
    let clean_name = match safe_filename(&filename) {
        Ok(n) => n,
        Err(status) => return json_error(status, "Invalid filename"),
    };
    let uploads_dir = match state.inner.dirs.read() {
        Ok(d) => d.uploads.clone(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let file_path = match safe_resolve(&uploads_dir, &clean_name) {
        Ok(p) => p,
        Err(status) => return json_error(status, "Invalid media path"),
    };
    if !tokio::fs::metadata(&file_path).await.map(|m| m.is_file()).unwrap_or(false) {
        return json_error(StatusCode::NOT_FOUND, "File not found");
    }
    let sub_idx = query.track.unwrap_or(0);
    match tokio::task::spawn_blocking(move || extract_subtitle_webvtt_sync(&file_path, sub_idx)).await {
        Ok(Ok(vtt)) => ([(header::CONTENT_TYPE, "text/vtt; charset=utf-8")], vtt).into_response(),
        Ok(Err((st, msg))) => json_error(st, msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Subtitle extraction failed"),
    }
}

/// Trims a media clip into `converted` via `ffmpeg` (`POST /api/media/trim`), accepting both form and multipart.
pub async fn trim_media(State(state): State<AppState>, req: Request) -> Response {
    let fields = match extract_form_fields(&state, req).await {
        Ok(m) => m,
        Err(_) => {
            return Json(json!({
                "success": false,
                "error": "Invalid trim request payload"
            }))
            .into_response()
        }
    };

    let filename = fields.get("filename").cloned().unwrap_or_default();
    let source_area = fields
        .get("source_area")
        .cloned()
        .unwrap_or_else(|| "uploads".to_string());
    let start_sec = match fields.get("start_sec").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => 0.0,
        Some(raw) => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => v,
            _ => {
                return Json(json!({
                    "success": false,
                    "error": "Invalid start_sec value."
                }))
                .into_response()
            }
        },
    };
    let end_sec = match fields.get("end_sec").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => 10.0,
        Some(raw) => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => v,
            _ => {
                return Json(json!({
                    "success": false,
                    "error": "Invalid end_sec value."
                }))
                .into_response()
            }
        },
    };
    let output_name = fields.get("output_name").cloned().unwrap_or_default();

    let (uploads_dir, converted_dir) = match state.inner.dirs.read() {
        Ok(d) => (d.uploads.clone(), d.converted.clone()),
        Err(_) => {
            return Json(json!({ "success": false, "error": "Workspace lock poisoned" }))
                .into_response()
        }
    };

    let res = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let clean_name = safe_filename(&filename).map_err(|_| "Invalid filename".to_string())?;
        let base_dir = if source_area.trim().eq_ignore_ascii_case("converted") {
            &converted_dir
        } else {
            &uploads_dir
        };
        let src_path =
            safe_resolve(base_dir, &clean_name).map_err(|_| "Invalid source path".to_string())?;
        if !src_path.is_file() {
            return Err("Source media file not found".to_string());
        }

        let s = start_sec.max(0.0);
        let e = end_sec;
        if !s.is_finite() || !e.is_finite() || e <= s {
            return Err("End time must be greater than start time.".to_string());
        }

        std::fs::create_dir_all(&converted_dir)
            .map_err(|err| format!("Failed creating converted directory: {err}"))?;
        let ext = src_path
            .extension()
            .and_then(|x| x.to_str())
            .filter(|x| !x.is_empty())
            .unwrap_or("mp4");
        let src_stem = src_path
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or("clip");
        let default_stem = format!("{src_stem}_clip_{}s_{}s", s as u64, e as u64);
        let raw_out = if output_name.trim().is_empty() {
            default_stem.clone()
        } else {
            safe_filename(&output_name).map_err(|_| "Invalid output filename".to_string())?
        };
        let out_stem = Path::new(&raw_out)
            .file_stem()
            .and_then(|x| x.to_str())
            .filter(|x| !x.is_empty())
            .unwrap_or(&default_stem);
        let out_filename = format!("{out_stem}.{ext}");
        let out_path = safe_resolve(&converted_dir, &out_filename)
            .map_err(|_| "Invalid output path".to_string())?;

        let Some(ffmpeg_bin) = locate_binary("ffmpeg") else {
            return Err("FFmpeg is not available in this environment.".to_string());
        };

        let s_str = format!("{s:.3}");
        let e_str = format!("{e:.3}");
        let mut copy_cmd = Command::new(&ffmpeg_bin);
        hide_console_window(&mut copy_cmd);
        let copy_out = copy_cmd
            .args(["-y", "-ss", &s_str, "-to", &e_str, "-i"])
            .arg(&src_path)
            .args(["-c", "copy", "-avoid_negative_ts", "make_zero"])
            .arg(&out_path)
            .output()
            .map_err(|err| format!("Failed launching FFmpeg: {err}"))?;

        let mut mode = "lossless-copy";
        let copy_ok = copy_out.status.success()
            && std::fs::metadata(&out_path).map(|m| m.len() > 0).unwrap_or(false);
        if !copy_ok {
            let mut reenc_cmd = Command::new(&ffmpeg_bin);
            hide_console_window(&mut reenc_cmd);
            let reenc = reenc_cmd
                .args(["-y", "-ss", &s_str, "-to", &e_str, "-i"])
                .arg(&src_path)
                .arg(&out_path)
                .output()
                .map_err(|err| format!("Failed launching FFmpeg fallback: {err}"))?;
            let reenc_ok = reenc.status.success()
                && std::fs::metadata(&out_path).map(|m| m.len() > 0).unwrap_or(false);
            if !reenc_ok {
                let _ = std::fs::remove_file(&out_path);
                let err_msg = String::from_utf8_lossy(&reenc.stderr).trim().to_string();
                let tail = err_msg
                    .chars()
                    .rev()
                    .take(240)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>();
                return Err(if tail.is_empty() {
                    "FFmpeg trim failed".to_string()
                } else {
                    tail
                });
            }
            mode = "re-encoded";
        }

        let size = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
        let duration = ((e - s) * 1000.0).round() / 1000.0;
        Ok(json!({
            "success": true,
            "filename": out_filename,
            "mode": mode,
            "duration": duration,
            "size": size,
        }))
    })
    .await;

    match res {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(msg)) => Json(json!({ "success": false, "error": msg })).into_response(),
        Err(_) => Json(json!({ "success": false, "error": "Media trim task panicked" })).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Barrier;
    use std::time::Duration;

    #[test]
    fn test_concurrent_audio_track_remux_serializes_atomic_rename_and_isolates_same_stem() {
        let dir = tempfile::tempdir().unwrap();
        let uploads_dir = dir.path().join("uploads");
        std::fs::create_dir_all(&uploads_dir).unwrap();

        let clip_mp4 = uploads_dir.join("clip.mp4");
        let clip_mkv = uploads_dir.join("clip.mkv");
        std::fs::write(&clip_mp4, b"MP4_SOURCE_DATA").unwrap();
        std::fs::write(&clip_mkv, b"MKV_SOURCE_DATA").unwrap();

        let expected_mp4_out = Arc::new(b"FTYP_FASTSTART_COMPLETE_TRACK_1_".repeat(512));
        let runs = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let uploads_c = uploads_dir.clone();
            let src_c = clip_mp4.clone();
            let runs_c = Arc::clone(&runs);
            let bar_c = Arc::clone(&barrier);
            let payload_c = Arc::clone(&expected_mp4_out);
            let payload_verify = Arc::clone(&expected_mp4_out);

            handles.push(std::thread::spawn(move || {
                bar_c.wait();
                let out_path = ensure_audio_track_mp4_with_runner(
                    &uploads_c,
                    &src_c,
                    1,
                    move |_src, tmp_out, _track| {
                        runs_c.fetch_add(1, Ordering::SeqCst);
                        let mut f = std::fs::File::create(tmp_out).unwrap();
                        f.write_all(&payload_c[..64]).unwrap();
                        f.flush().unwrap();
                        // Simulate slow FFmpeg execution while sibling threads race.
                        std::thread::sleep(Duration::from_millis(50));
                        f.write_all(&payload_c[64..]).unwrap();
                        f.flush().unwrap();
                        Ok(())
                    },
                )
                .expect("remux must succeed");
                let actual = std::fs::read(&out_path).unwrap();
                assert_eq!(actual, payload_verify.as_slice());
                out_path
            }));
        }

        let mp4_paths: Vec<PathBuf> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(runs.load(Ordering::SeqCst), 1, "expected exactly 1 remux run across 8 racers");
        for p in &mp4_paths[1..] {
            assert_eq!(p, &mp4_paths[0]);
        }

        // Same stem with different extension (`clip.mkv` vs `clip.mp4`) must not collide.
        let mkv_out = ensure_audio_track_mp4_with_runner(
            &uploads_dir,
            &clip_mkv,
            1,
            |_src, tmp_out, _track| {
                runs.fetch_add(1, Ordering::SeqCst);
                std::fs::write(tmp_out, b"MKV_REMUXED_TRACK_1").unwrap();
                Ok(())
            },
        )
        .expect("mkv remux must succeed");
        assert_ne!(mkv_out, mp4_paths[0]);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        assert_eq!(std::fs::read(&mkv_out).unwrap(), b"MKV_REMUXED_TRACK_1");

        // Failure must clean up partial temp file and never publish cached output.
        let fail_res = ensure_audio_track_mp4_with_runner(
            &uploads_dir,
            &clip_mp4,
            2,
            |_src, tmp_out, _track| {
                std::fs::write(tmp_out, b"CORRUPT_PARTIAL").unwrap();
                Err((StatusCode::BAD_REQUEST, "ffmpeg failed"))
            },
        );
        assert_eq!(fail_res, Err((StatusCode::BAD_REQUEST, "ffmpeg failed")));

        let cache_entries: Vec<String> = std::fs::read_dir(uploads_dir.join(".track_cache"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !cache_entries.iter().any(|n| n.ends_with(".tmp.mp4")),
            "leftover temp file in .track_cache: {cache_entries:?}"
        );
        assert_eq!(cache_entries.len(), 2);
    }

    #[test]
    fn local_media_id_validation_and_mime_allowlist() {
        assert!(is_valid_local_folder_id("v_12345"));
        assert!(is_valid_local_folder_id("a_-1739773001"));
        assert!(is_valid_local_folder_id("i_-123456"));
        assert!(!is_valid_local_folder_id("x_123"));
        assert!(!is_valid_local_folder_id("v_../123"));
        assert!(!is_valid_local_folder_id("v_"));

        assert!(is_valid_local_item_id("v_999"));
        assert!(is_valid_local_item_id("a_42"));
        assert!(is_valid_local_item_id("i_777"));
        assert!(!is_valid_local_item_id("v_-5"));
        assert!(!is_valid_local_item_id("v_1;drop"));
        assert!(!is_valid_local_item_id("../etc/passwd"));

        assert_eq!(sanitize_local_media_mime("v_1", Some("video/x-matroska")), "video/x-matroska");
        assert_eq!(sanitize_local_media_mime("v_1", Some("text/html")), "video/mp4");
        assert_eq!(sanitize_local_media_mime("a_1", Some("application/javascript")), "audio/mpeg");
    }

    #[test]
    fn mkv_ebml_fallback_parses_dts_atmos_aac_and_subs() {
        fn ebml_elem(id: &[u8], payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::from(id);
            let sz = payload.len();
            if sz < 127 {
                out.push(0x80 | (sz as u8));
            } else {
                out.push(0x40 | ((sz >> 8) as u8));
                out.push((sz & 0xFF) as u8);
            }
            out.extend_from_slice(payload);
            out
        }
        let mut entry_dts = Vec::new();
        entry_dts.extend_from_slice(&ebml_elem(&[0xD7], &[2]));
        entry_dts.extend_from_slice(&ebml_elem(&[0x83], &[2])); // audio
        entry_dts.extend_from_slice(&ebml_elem(&[0x86], b"A_DTS"));
        entry_dts.extend_from_slice(&ebml_elem(&[0x22, 0xB5, 0x9C], b"tel"));
        entry_dts.extend_from_slice(&ebml_elem(&[0x53, 0x6E], b"Telugu DTS"));
        entry_dts.extend_from_slice(&ebml_elem(&[0xE1], &ebml_elem(&[0x9F], &[6])));

        let mut entry_sub = Vec::new();
        entry_sub.extend_from_slice(&ebml_elem(&[0xD7], &[3]));
        entry_sub.extend_from_slice(&ebml_elem(&[0x83], &[17])); // subtitle
        entry_sub.extend_from_slice(&ebml_elem(&[0x86], b"S_TEXT/UTF8"));
        entry_sub.extend_from_slice(&ebml_elem(&[0x22, 0xB5, 0x9C], b"eng"));

        let mut tracks_payload = Vec::new();
        tracks_payload.extend_from_slice(&ebml_elem(&[0xAE], &entry_dts));
        tracks_payload.extend_from_slice(&ebml_elem(&[0xAE], &entry_sub));
        let tracks_box = ebml_elem(&[0x16, 0x54, 0xAE, 0x6B], &tracks_payload);

        let (audio, subs) = parse_mkv_tracks_from_bytes(&tracks_box);
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0]["codec"], "DTS");
        assert_eq!(audio[0]["language"], "tel");
        assert_eq!(audio[0]["channels"], 6);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0]["codec"], "SUBRIP");
        assert_eq!(subs[0]["language"], "eng");
    }

    #[test]
    fn sidecar_subtitles_scan_and_convert_match_backend() {
        let dir = tempfile::tempdir().unwrap();
        let movies = dir.path().join("Subtitled");
        std::fs::create_dir_all(&movies).unwrap();
        let movie = movies.join("Movie.2024.mkv");
        std::fs::write(&movie, b"FAKE_VIDEO_DATA").unwrap();
        std::fs::write(
            movies.join("Movie.2024.en.srt"),
            "1\n01:02:03,450 --> 01:02:05,000\nHello world\n",
        )
        .unwrap();
        std::fs::write(
            movies.join("Movie.2024.hi.ass"),
            "[Script Info]\nTitle: Test\n\n[Events]\n\
             Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
             Dialogue: 0,0:00:01.50,0:00:03.25,Default,,0,0,0,,{\\i1}Namaste{\\i0}\n",
        )
        .unwrap();
        std::fs::write(
            movies.join("Movie.2024.lrc"),
            "[ar:Artist]\n[00:01.50]First line\n[00:03.00]Second line\n",
        )
        .unwrap();
        std::fs::write(
            movies.join("Movie.2024.smi"),
            "<SAMI><BODY><SYNC Start=1000><P>Hi<br>there<SYNC Start=3000><P>Bye</BODY></SAMI>",
        )
        .unwrap();
        let mut utf16_vtt = vec![0xFF, 0xFE];
        for unit in "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nTamil VTT\n".encode_utf16() {
            utf16_vtt.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(movies.join("Movie.2024.ta.vtt"), utf16_vtt).unwrap();
        std::fs::write(
            movies.join("Movie.srt"),
            "1\n00:00:00,500 --> 00:00:01,500\nShort name\n",
        )
        .unwrap();
        std::fs::write(
            movies.join("Other.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\nX\n",
        )
        .unwrap();
        std::fs::write(
            movies.join("Movie.2024Extra.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\nX\n",
        )
        .unwrap();
        std::fs::write(
            movies.join(".Movie.2024.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\nX\n",
        )
        .unwrap();
        std::fs::write(movies.join("Movie.2024.txt"), "not a subtitle").unwrap();

        let tracks = probe_subtitle_tracks_sync(&movie);
        assert_eq!(tracks.len(), 6);
        assert_eq!(tracks[0]["sub_index"], 0);
        assert_eq!(tracks[0]["language"], "en");
        assert_eq!(tracks[0]["title"], "Movie.2024.en.srt");
        assert_eq!(tracks[0]["codec"], "SRT");
        assert_eq!(tracks[1]["language"], "hi");
        assert_eq!(tracks[1]["codec"], "ASS");
        assert_eq!(tracks[2]["language"], "und");
        assert_eq!(tracks[2]["codec"], "LRC");
        assert_eq!(tracks[3]["language"], "und");
        assert_eq!(tracks[3]["codec"], "SMI");
        assert_eq!(tracks[4]["language"], "ta");
        assert_eq!(tracks[4]["codec"], "VTT");
        assert_eq!(tracks[5]["title"], "Movie.srt");
        assert_eq!(tracks[5]["language"], "und");

        let srt = extract_subtitle_webvtt_sync(&movie, 0).unwrap();
        assert!(srt.starts_with("WEBVTT"));
        assert!(srt.contains("01:02:03.450 --> 01:02:05.000\nHello world"));
        let ass = extract_subtitle_webvtt_sync(&movie, 1).unwrap();
        assert!(ass.contains("00:00:01.500 --> 00:00:03.250\nNamaste"));
        let lrc = extract_subtitle_webvtt_sync(&movie, 2).unwrap();
        assert!(lrc.contains("00:00:01.500 --> 00:00:03.000\nFirst line"));
        assert!(lrc.contains("00:00:03.000 --> 00:00:07.000\nSecond line"));
        let smi = extract_subtitle_webvtt_sync(&movie, 3).unwrap();
        assert!(smi.contains("00:00:01.000 --> 00:00:03.000\nHi\nthere"));
        assert!(smi.contains("00:00:03.000 --> 00:00:07.000\nBye"));
        let vtt = extract_subtitle_webvtt_sync(&movie, 4).unwrap();
        assert!(vtt.contains("Tamil VTT"));
        let short_srt = extract_subtitle_webvtt_sync(&movie, 5).unwrap();
        assert!(short_srt.contains("00:00:00.500 --> 00:00:01.500\nShort name"));
        assert_eq!(
            extract_subtitle_webvtt_sync(&movie, 99).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn hook_sidecar_payload_matches_and_orders_like_filesystem_scan() {
        assert!(is_valid_hook_media_item_id("v_42"));
        assert!(is_valid_hook_media_item_id("a_7"));
        assert!(is_valid_hook_media_item_id("i_9"));
        assert!(!is_valid_hook_media_item_id("f_42"));
        assert!(!is_valid_hook_media_item_id("v_-1"));
        assert!(!is_valid_hook_media_item_id("s_42"));
        assert!(is_valid_hook_sidecar_id("s_42"));
        assert!(!is_valid_hook_sidecar_id("s_"));
        assert!(!is_valid_hook_sidecar_id("v_1"));

        let payload = json!({
            "media_name": "Movie.2024.mkv",
            "sidecars": [
                {"id": "s_9", "name": "Movie.2024.ta.vtt"},
                {"id": "s_2", "name": "Movie.2024.en.srt"},
                {"id": "s_3", "name": "Movie.2024.hi.ass"},
                {"id": "s_4", "name": "Movie.2024.lrc"},
                {"id": "s_5", "name": "Movie.2024.smi"},
                {"id": "s_6", "name": "Movie.srt"},
                {"id": "s_2", "name": "Movie.2024.en.srt"},
                {"id": "s_7", "name": "Other.srt"},
                {"id": "s_8", "name": "Movie.2024Extra.srt"},
                {"id": "s_10", "name": ".Movie.2024.srt"},
                {"id": "s_11", "name": "../Movie.2024.srt"},
                {"id": "s_12", "name": "Movie.2024.txt"},
                {"id": "v_13", "name": "Movie.2024.bad.srt"},
                {"id": "s_14", "name": "Movie.2024.eng.SRT"},
            ]
        })
        .to_string();

        let (media_name, candidates) = parse_hook_sidecar_payload(&payload);
        assert_eq!(media_name, "Movie.2024.mkv");
        assert_eq!(candidates.len(), 10);
        let mut subtitles = vec![json!({
            "sub_index": 0,
            "stream_index": 0,
            "language": "eng",
            "title": "Embedded",
            "codec": "SUBRIP",
        })];
        append_hook_sidecar_tracks(&media_name, candidates, &mut subtitles);
        assert_eq!(subtitles.len(), 8);
        let summary: Vec<(u64, String, String, String)> = subtitles
            .iter()
            .map(|t| {
                (
                    t["sub_index"].as_u64().unwrap(),
                    t["language"].as_str().unwrap().to_string(),
                    t["title"].as_str().unwrap().to_string(),
                    t["codec"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (0, "eng".into(), "Embedded".into(), "SUBRIP".into()),
                (1, "en".into(), "Movie.2024.en.srt".into(), "SRT".into()),
                (2, "en".into(), "Movie.2024.eng.SRT".into(), "SRT".into()),
                (3, "hi".into(), "Movie.2024.hi.ass".into(), "ASS".into()),
                (4, "und".into(), "Movie.2024.lrc".into(), "LRC".into()),
                (5, "und".into(), "Movie.2024.smi".into(), "SMI".into()),
                (6, "ta".into(), "Movie.2024.ta.vtt".into(), "VTT".into()),
                (7, "und".into(), "Movie.srt".into(), "SRT".into()),
            ]
        );
        assert_eq!(
            subtitle_bytes_to_webvtt("srt", b"1\n01:02:03,450 --> 01:02:05,000\nHi\n")
                .unwrap()
                .contains("01:02:03.450 --> 01:02:05.000\nHi"),
            true
        );
    }
}
