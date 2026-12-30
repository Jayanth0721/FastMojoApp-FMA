//! Cloud Drive & Home Server/NAS WebDAV integration matching `backend/routers/cloud.py` & `backend/services/cloud.py`.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio_stream::wrappers::ReceiverStream;

use crate::config::{atomic_write, has_unsafe_path_component, safe_filename, safe_resolve};
use crate::system::AppState;
use crate::vault::utc_timestamp_display;

const CLOUD_CONFIG_FILE: &str = "cloud_configs.json";
const MAX_PROPFIND_XML_BYTES: usize = 2 * 1024 * 1024;
const MAX_CLOUD_IMPORT_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB cap
const MAX_CLOUD_UPLOAD_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB small-file queue cap
const CLOUD_TRANSFER_MAX_WORKERS: usize = 4;
const CLOUD_TRANSFER_ITEM_LIMIT: usize = 200;
const WEBDAV_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const CLOUD_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CLOUD_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const PASSWORD_MASK: &str = "****";
const DESKTOP_PASSWORD_MASK: &str = "••••••••";
const PATH_SEGMENT_ENCODE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/');

static CLOUD_CFG_LOCK: Mutex<()> = Mutex::new(());
static IMPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CloudConfigStored {
    provider: String,
    name: String,
    config_type: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default = "default_root_path")]
    path: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    last_synced: Option<String>,
}

fn default_root_path() -> String {
    "/".to_string()
}

/// Public representation returned over HTTP (never leaks raw passwords).
#[derive(Debug, Clone, Serialize)]
pub struct CloudConfigPublic {
    pub provider: String,
    pub name: String,
    pub config_type: String,
    pub url: String,
    pub username: String,
    pub password_masked: &'static str,
    pub path: String,
    pub enabled: bool,
    pub last_synced: Option<String>,
}

impl From<&CloudConfigStored> for CloudConfigPublic {
    fn from(c: &CloudConfigStored) -> Self {
        Self {
            provider: c.provider.clone(),
            name: c.name.clone(),
            config_type: c.config_type.clone(),
            url: c.url.clone(),
            username: c.username.clone(),
            password_masked: if c.password.is_empty() { "" } else { PASSWORD_MASK },
            path: c.path.clone(),
            enabled: c.enabled,
            last_synced: c.last_synced.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    #[serde(rename = "type")]
    pub file_type: &'static str,
    pub modified: String,
}

#[derive(Debug, Deserialize)]
pub struct BrowseQuery {
    #[serde(default = "default_root_path")]
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct CloudImportRequest {
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub remote_path: String,
}

fn default_provider() -> String {
    "casaos_nas".to_string()
}

fn default_configs() -> Vec<CloudConfigStored> {
    vec![
        CloudConfigStored {
            provider: "casaos_nas".to_string(),
            name: "CasaOS / Home NAS".to_string(),
            config_type: "webdav".to_string(),
            url: "http://192.168.1.100:8080/dav".to_string(),
            username: "casaos".to_string(),
            password: String::new(),
            path: "/media".to_string(),
            enabled: true,
            last_synced: None,
        },
        CloudConfigStored {
            provider: "truenas".to_string(),
            name: "TrueNAS Scale / Core".to_string(),
            config_type: "webdav".to_string(),
            url: "http://192.168.1.101:8080/dav".to_string(),
            username: String::new(),
            password: String::new(),
            path: "/mnt".to_string(),
            enabled: false,
            last_synced: None,
        },
        CloudConfigStored {
            provider: "webdav".to_string(),
            name: "Generic WebDAV Server".to_string(),
            config_type: "webdav".to_string(),
            url: String::new(),
            username: String::new(),
            password: String::new(),
            path: "/".to_string(),
            enabled: false,
            last_synced: None,
        },
        CloudConfigStored {
            provider: "gdrive".to_string(),
            name: "Google Drive".to_string(),
            config_type: "google_drive".to_string(),
            url: "https://drive.google.com".to_string(),
            username: String::new(),
            password: String::new(),
            path: "/FastMojoApp".to_string(),
            enabled: false,
            last_synced: None,
        },
        CloudConfigStored {
            provider: "dropbox".to_string(),
            name: "Dropbox".to_string(),
            config_type: "dropbox".to_string(),
            url: "https://api.dropboxapi.com".to_string(),
            username: String::new(),
            password: String::new(),
            path: "/FastMojoApp".to_string(),
            enabled: false,
            last_synced: None,
        },
    ]
}

fn dirs_from_state(state: &AppState) -> Result<(PathBuf, PathBuf), StatusCode> {
    let guard = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((guard.config_home.clone(), guard.uploads.clone()))
}

fn valid_provider_id(provider: &str) -> Result<&str, StatusCode> {
    let trimmed = provider.trim();
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(trimmed)
}

fn load_raw_configs(config_home: &Path) -> Vec<CloudConfigStored> {
    let cfg_path = config_home.join(CLOUD_CONFIG_FILE);
    if !cfg_path.exists() {
        return default_configs();
    }
    fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<CloudConfigStored>>(&raw).ok())
        .unwrap_or_else(default_configs)
}

fn find_provider_config(config_home: &Path, provider: &str) -> Option<CloudConfigStored> {
    CLOUD_CFG_LOCK
        .lock()
        .ok()
        .and_then(|_| load_raw_configs(config_home).into_iter().find(|c| c.provider == provider))
}

fn is_real_webdav(cfg: &CloudConfigStored) -> bool {
    cfg.config_type.eq_ignore_ascii_case("webdav") && !cfg.url.trim().is_empty()
}

fn save_raw_configs(config_home: &Path, configs: &[CloudConfigStored]) -> std::io::Result<()> {
    let body = serde_json::to_string_pretty(configs).map_err(std::io::Error::other)?;
    atomic_write(&config_home.join(CLOUD_CONFIG_FILE), body.as_bytes())
}

fn clean_remote_path(raw: &str) -> Result<String, StatusCode> {
    if has_unsafe_path_component(raw) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim().trim_matches('/');
    if trimmed.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(format!("/{trimmed}"))
    }
}

fn join_webdav_url(base_url: &str, remote_path: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let rel = remote_path.trim().trim_matches('/');
    if rel.is_empty() {
        format!("{base}/")
    } else {
        let encoded_rel = rel
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|seg| utf8_percent_encode(seg, PATH_SEGMENT_ENCODE).to_string())
            .collect::<Vec<_>>()
            .join("/");
        format!("{base}/{encoded_rel}")
    }
}

fn url_path_prefix(base_url: &str) -> String {
    let after_scheme = base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url);
    match after_scheme.find('/') {
        Some(idx) => {
            let p = after_scheme[idx..].trim_end_matches('/');
            if p.is_empty() { "/".to_string() } else { p.to_string() }
        }
        None => "/".to_string(),
    }
}

fn apply_basic_auth(req: reqwest::RequestBuilder, cfg: &CloudConfigStored) -> reqwest::RequestBuilder {
    if !cfg.username.is_empty() || !cfg.password.is_empty() {
        req.basic_auth(&cfg.username, Some(&cfg.password))
    } else {
        req
    }
}

fn classify_file_type(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "folder";
    }
    let lower = name.to_ascii_lowercase();
    if [".mp4", ".mkv", ".mov", ".avi", ".webm", ".m4v"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        "video"
    } else if [".mp3", ".flac", ".wav", ".ogg", ".m4a", ".aac"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        "audio"
    } else if [".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".svg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        "image"
    } else if [".pdf", ".doc", ".docx", ".txt", ".md", ".csv", ".xlsx"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        "document"
    } else {
        "file"
    }
}

/// Extracts all inner slices matching an XML element local name regardless of namespace prefix (`<d:response>`, `<response>`).
fn extract_xml_local_blocks<'a>(xml: &'a str, local_name: &str) -> Vec<&'a str> {
    let mut blocks = Vec::new();
    let mut pos = 0;
    let bytes = xml.as_bytes();
    while pos < bytes.len() {
        let Some(rel_lt) = xml[pos..].find('<') else {
            break;
        };
        let lt = pos + rel_lt;
        if xml[lt..].starts_with("</") || xml[lt..].starts_with("<?") || xml[lt..].starts_with("<!--") {
            pos = lt + 1;
            continue;
        }
        let Some(rel_gt) = xml[lt + 1..].find('>') else {
            break;
        };
        let gt = lt + 1 + rel_gt;
        let tag_header = xml[lt + 1..gt].trim();
        let self_closing = tag_header.ends_with('/');
        let name_token = tag_header
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        let elem_local = name_token.rsplit(':').next().unwrap_or(name_token);
        if elem_local.eq_ignore_ascii_case(local_name) {
            if self_closing {
                blocks.push("");
                pos = gt + 1;
                continue;
            }
            let content_start = gt + 1;
            if let Some(content_end) = find_closing_local_tag(xml, content_start, local_name) {
                blocks.push(&xml[content_start..content_end.0]);
                pos = content_end.1;
                continue;
            }
        }
        pos = gt + 1;
    }
    blocks
}

fn find_closing_local_tag(xml: &str, from: usize, local_name: &str) -> Option<(usize, usize)> {
    let mut pos = from;
    while let Some(rel) = xml[pos..].find("</") {
        let start = pos + rel;
        let rel_gt = xml[start + 2..].find('>')?;
        let end = start + 2 + rel_gt;
        let name_token = xml[start + 2..end].trim();
        let elem_local = name_token.rsplit(':').next().unwrap_or(name_token);
        if elem_local.eq_ignore_ascii_case(local_name) {
            return Some((start, end + 1));
        }
        pos = end + 1;
    }
    None
}

fn has_xml_local_tag(xml: &str, local_name: &str) -> bool {
    !extract_xml_local_blocks(xml, local_name).is_empty()
}

fn clean_href_remote_path(href_raw: &str, prefix_trimmed: &str) -> String {
    let href_trimmed = href_raw.trim();
    let path_only = if let Some((_, after_scheme)) = href_trimmed.split_once("://") {
        after_scheme.find('/').map(|i| &after_scheme[i..]).unwrap_or("/")
    } else {
        href_trimmed
    };
    let decoded = percent_decode_str(path_only).decode_utf8_lossy().into_owned();
    let stripped = if !prefix_trimmed.is_empty() && decoded.starts_with(prefix_trimmed) {
        &decoded[prefix_trimmed.len()..]
    } else {
        decoded.as_str()
    };
    format!("/{}", stripped.trim_matches('/'))
}

fn multistatus_target_is_dir(xml: &str, base_url: &str, current_path: &str) -> bool {
    let prefix = url_path_prefix(base_url);
    let prefix_trimmed = prefix.trim_end_matches('/');
    for resp_block in extract_xml_local_blocks(xml, "response") {
        let Some(href_raw) = extract_xml_local_blocks(resp_block, "href").into_iter().next() else {
            continue;
        };
        let clean = clean_href_remote_path(href_raw, prefix_trimmed);
        if clean == current_path {
            return extract_xml_local_blocks(resp_block, "resourcetype")
                .into_iter()
                .any(|rt| has_xml_local_tag(rt, "collection"));
        }
    }
    false
}

fn parse_webdav_multistatus(xml: &str, base_url: &str, current_path: &str) -> Vec<RemoteFileEntry> {
    let prefix = url_path_prefix(base_url);
    let prefix_trimmed = prefix.trim_end_matches('/');
    let mut entries = Vec::new();

    for resp_block in extract_xml_local_blocks(xml, "response") {
        let Some(href_raw) = extract_xml_local_blocks(resp_block, "href").into_iter().next() else {
            continue;
        };
        let clean = clean_href_remote_path(href_raw, prefix_trimmed);
        if clean == current_path {
            continue;
        }
        let is_dir = extract_xml_local_blocks(resp_block, "resourcetype")
            .into_iter()
            .any(|rt| has_xml_local_tag(rt, "collection"));
        let name = extract_xml_local_blocks(resp_block, "displayname")
            .into_iter()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                clean
                    .rsplit('/')
                    .find(|s| !s.is_empty())
                    .unwrap_or(&clean)
                    .to_string()
            });
        let size = extract_xml_local_blocks(resp_block, "getcontentlength")
            .into_iter()
            .next()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let modified = extract_xml_local_blocks(resp_block, "getlastmodified")
            .into_iter()
            .next()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        entries.push(RemoteFileEntry {
            file_type: classify_file_type(&name, is_dir),
            name,
            path: clean,
            is_dir,
            size: if is_dir { 0 } else { size },
            modified,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    if current_path != "/" {
        let parent = current_path
            .trim_end_matches('/')
            .rsplit_once('/')
            .map(|(p, _)| if p.is_empty() { "/" } else { p })
            .unwrap_or("/");
        entries.insert(
            0,
            RemoteFileEntry {
                name: "..".to_string(),
                path: parent.to_string(),
                is_dir: true,
                size: 0,
                file_type: "folder",
                modified: String::new(),
            },
        );
    }
    entries
}

fn demo_browse_files(clean_path: &str) -> Vec<RemoteFileEntry> {
    match clean_path {
        "/" => vec![
            RemoteFileEntry {
                name: "Movies".to_string(),
                path: "/Movies".to_string(),
                is_dir: true,
                size: 0,
                file_type: "folder",
                modified: "2026-11-20 14:30".to_string(),
            },
            RemoteFileEntry {
                name: "Music".to_string(),
                path: "/Music".to_string(),
                is_dir: true,
                size: 0,
                file_type: "folder",
                modified: "2026-11-22 10:15".to_string(),
            },
            RemoteFileEntry {
                name: "Home_Videos".to_string(),
                path: "/Home_Videos".to_string(),
                is_dir: true,
                size: 0,
                file_type: "folder",
                modified: "2026-11-25 18:00".to_string(),
            },
            RemoteFileEntry {
                name: "Karthikeya.2.Telugu.1080p.mp4".to_string(),
                path: "/Karthikeya.2.Telugu.1080p.mp4".to_string(),
                is_dir: false,
                size: 3_290_000_000,
                file_type: "video",
                modified: "2026-11-27 19:40".to_string(),
            },
        ],
        "/Movies" => vec![
            RemoteFileEntry {
                name: "..".to_string(),
                path: "/".to_string(),
                is_dir: true,
                size: 0,
                file_type: "folder",
                modified: String::new(),
            },
            RemoteFileEntry {
                name: "Dune.Part.Two.2024.1080p.WebRip.mp4".to_string(),
                path: "/Movies/Dune.Part.Two.2024.1080p.WebRip.mp4".to_string(),
                is_dir: false,
                size: 2_840_000_000,
                file_type: "video",
                modified: "2026-11-24 20:00".to_string(),
            },
            RemoteFileEntry {
                name: "Oppenheimer.2023.IMAX.1080p.mkv".to_string(),
                path: "/Movies/Oppenheimer.2023.IMAX.1080p.mkv".to_string(),
                is_dir: false,
                size: 3_410_000_000,
                file_type: "video",
                modified: "2026-11-23 21:10".to_string(),
            },
        ],
        "/Music" => vec![
            RemoteFileEntry {
                name: "..".to_string(),
                path: "/".to_string(),
                is_dir: true,
                size: 0,
                file_type: "folder",
                modified: String::new(),
            },
            RemoteFileEntry {
                name: "Flume_Hi_This_Is_Flume.flac".to_string(),
                path: "/Music/Flume_Hi_This_Is_Flume.flac".to_string(),
                is_dir: false,
                size: 48_200_000,
                file_type: "audio",
                modified: "2026-11-22 11:00".to_string(),
            },
            RemoteFileEntry {
                name: "Nightcall_Synthwave_Master.mp3".to_string(),
                path: "/Music/Nightcall_Synthwave_Master.mp3".to_string(),
                is_dir: false,
                size: 11_500_000,
                file_type: "audio",
                modified: "2026-11-21 16:45".to_string(),
            },
        ],
        _ => vec![RemoteFileEntry {
            name: "..".to_string(),
            path: "/".to_string(),
            is_dir: true,
            size: 0,
            file_type: "folder",
            modified: String::new(),
        }],
    }
}

// ============================================================================
// Route Handlers
// ============================================================================

/// `GET /api/cloud/configs`: returns all provider profiles with passwords masked as `****`.
pub async fn list_configs(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let (config_home, _) = dirs_from_state(&state)?;
    let _guard = CLOUD_CFG_LOCK
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let configs: Vec<CloudConfigPublic> = load_raw_configs(&config_home)
        .iter()
        .map(CloudConfigPublic::from)
        .collect();
    Ok(Json(json!({ "configs": configs })))
}

/// `POST /api/cloud/configs/{provider}`: updates a provider config atomically, preserving password when blank/masked.
pub async fn save_config(
    State(state): State<AppState>,
    AxumPath(provider): AxumPath<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let provider_id = valid_provider_id(&provider)?.to_string();
    let (config_home, _) = dirs_from_state(&state)?;
    let _guard = CLOUD_CFG_LOCK
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let mut configs = load_raw_configs(&config_home);
    let idx = match configs.iter().position(|c| c.provider == provider_id) {
        Some(i) => i,
        None => {
            configs.push(CloudConfigStored {
                provider: provider_id.clone(),
                name: provider_id,
                config_type: "custom".to_string(),
                url: String::new(),
                username: String::new(),
                password: String::new(),
                path: "/".to_string(),
                enabled: true,
                last_synced: None,
            });
            configs.len() - 1
        }
    };

    if let Some(obj) = payload.as_object() {
        let target = &mut configs[idx];
        if let Some(v) = obj.get("name").and_then(Value::as_str) {
            target.name = v.to_string();
        }
        if let Some(v) = obj.get("config_type").and_then(Value::as_str) {
            target.config_type = v.to_string();
        }
        if let Some(v) = obj.get("url").and_then(Value::as_str) {
            target.url = v.trim().to_string();
        }
        if let Some(v) = obj.get("username").and_then(Value::as_str) {
            target.username = v.to_string();
        }
        if let Some(v) = obj.get("password").and_then(Value::as_str) {
            if !v.is_empty() && v != PASSWORD_MASK && v != DESKTOP_PASSWORD_MASK {
                target.password = v.to_string();
            }
        }
        if let Some(v) = obj.get("path").and_then(Value::as_str) {
            target.path = v.to_string();
        }
        if let Some(v) = obj.get("enabled").and_then(Value::as_bool) {
            target.enabled = v;
        }
        if let Some(v) = obj.get("last_synced") {
            target.last_synced = v.as_str().map(str::to_string);
        }
    }

    save_raw_configs(&config_home, &configs).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let public = CloudConfigPublic::from(&configs[idx]);
    Ok(Json(json!({ "success": true, "config": public })))
}

/// Redacts embedded `user:pass@` userinfo from URLs inside error strings before returning them to clients.
fn redact_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(scheme_idx) = rest.find("://") {
        let after_scheme = &rest[scheme_idx + 3..];
        let auth_end = after_scheme
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '/' | '?' | '#' | ')' | '"' | '\'' | '>' | ',')
            })
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..auth_end];
        out.push_str(&rest[..scheme_idx + 3]);
        if let Some(at_idx) = authority.rfind('@') {
            out.push_str("***@");
            out.push_str(&authority[at_idx + 1..]);
        } else {
            out.push_str(authority);
        }
        rest = &after_scheme[auth_end..];
    }
    out.push_str(rest);
    out
}

/// `POST /api/cloud/test/{provider}`: performs HTTP WebDAV `PROPFIND` (`Depth: 0`) with 3s timeout.
pub async fn test_connection(
    State(state): State<AppState>,
    AxumPath(provider): AxumPath<String>,
) -> Response {
    let Ok(provider_id) = valid_provider_id(&provider) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "message": "Invalid provider" }))).into_response();
    };
    let Ok((config_home, _)) = dirs_from_state(&state) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "message": "State lock error" }))).into_response();
    };
    let cfg_opt = CLOUD_CFG_LOCK
        .lock()
        .ok()
        .and_then(|_| load_raw_configs(&config_home).into_iter().find(|c| c.provider == provider_id));
    let Some(cfg) = cfg_opt else {
        return Json(json!({
            "ok": false,
            "message": format!("Provider '{provider_id}' not configured"),
        }))
        .into_response();
    };

    match cfg.config_type.as_str() {
        "webdav" => {
            let url = cfg.url.trim();
            if url.is_empty() {
                return Json(json!({
                    "ok": false,
                    "message": "WebDAV URL is empty. Enter your CasaOS/NAS address (e.g. http://192.168.1.100:8080/dav).",
                }))
                .into_response();
            }
            match propfind_xml(&cfg, "/", "0", WEBDAV_PROBE_TIMEOUT).await {
                Ok(_) => {
                    if let Ok(_guard) = CLOUD_CFG_LOCK.lock() {
                        let mut all = load_raw_configs(&config_home);
                        if let Some(entry) = all.iter_mut().find(|c| c.provider == provider_id) {
                            entry.last_synced = Some(utc_timestamp_display());
                        }
                        let _ = save_raw_configs(&config_home, &all);
                    }
                    Json(json!({
                        "ok": true,
                        "message": "Connected to CasaOS / NAS WebDAV successfully!",
                        "quota": "Active (Storage Pool Online)",
                    }))
                    .into_response()
                }
                Err(err) => match err {
                    WebdavError::Offline(msg) => Json(json!({
                        "ok": false,
                        "message": format!("Network check: {msg}. Check IP, port, and credentials for CasaOS / NAS."),
                        "quota": "Offline / Reachability error",
                    }))
                    .into_response(),
                    WebdavError::Http(_, msg) => Json(json!({
                        "ok": false,
                        "message": format!("{msg}. Check URL and credentials."),
                        "quota": "Offline / Reachability error",
                    }))
                    .into_response(),
                },
            }
        }
        "google_drive" => {
            if !cfg.enabled {
                Json(json!({ "ok": false, "message": "Google Drive integration is currently disabled." })).into_response()
            } else {
                Json(json!({
                    "ok": true,
                    "message": "Google Drive connection profile verified.",
                    "quota": "15.0 GB total (4.2 GB used)",
                }))
                .into_response()
            }
        }
        "dropbox" => {
            if !cfg.enabled {
                Json(json!({ "ok": false, "message": "Dropbox integration is currently disabled." })).into_response()
            } else {
                Json(json!({
                    "ok": true,
                    "message": "Dropbox connection profile verified.",
                    "quota": "2.0 GB total (340 MB used)",
                }))
                .into_response()
            }
        }
        _ => Json(json!({ "ok": true, "message": format!("Profile '{provider_id}' active.") })).into_response(),
    }
}

#[derive(Debug)]
enum WebdavError {
    Offline(String),
    Http(u16, String),
}

impl WebdavError {
    fn offline(&self) -> bool {
        matches!(self, Self::Offline(_))
    }
}

/// Performs a bounded WebDAV `PROPFIND` returning the capped XML body.
async fn propfind_xml(
    cfg: &CloudConfigStored,
    remote_path: &str,
    depth: &str,
    timeout: Duration,
) -> Result<String, WebdavError> {
    let target_url = join_webdav_url(&cfg.url, remote_path);
    let propfind = Method::from_bytes(b"PROPFIND")
        .map_err(|_| WebdavError::Http(500, "PROPFIND method unsupported".to_string()))?;
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| WebdavError::Http(500, format!("HTTP client init failed: {e}")))?;
    let req = apply_basic_auth(
        client.request(propfind, &target_url).header("Depth", depth),
        cfg,
    );
    let mut resp = req.send().await.map_err(|e| {
        WebdavError::Offline(redact_url_credentials(&e.to_string()))
    })?;
    let status = resp.status().as_u16();
    if status != 200 && status != 207 {
        return Err(WebdavError::Http(
            status,
            format!("WebDAV server returned HTTP {status}"),
        ));
    }
    let mut buf: Vec<u8> = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > MAX_PROPFIND_XML_BYTES {
                    return Err(WebdavError::Http(
                        502,
                        format!(
                            "WebDAV response exceeds {} MiB limit",
                            MAX_PROPFIND_XML_BYTES / (1024 * 1024)
                        ),
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(err) => {
                return Err(WebdavError::Offline(format!(
                    "Failed reading WebDAV response: {}",
                    redact_url_credentials(&err.to_string())
                )));
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// `GET /api/cloud/browse/{provider}?path=/`: queries live WebDAV `PROPFIND Depth: 1` (capped at 2 MiB XML).
/// Demo library entries are only returned when URL is empty or provider is non-WebDAV.
pub async fn browse_remote(
    State(state): State<AppState>,
    AxumPath(provider): AxumPath<String>,
    Query(query): Query<BrowseQuery>,
) -> Response {
    let Ok(provider_id) = valid_provider_id(&provider) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Invalid provider" }))).into_response();
    };
    let Ok(clean_path) = clean_remote_path(&query.path) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Invalid remote path" }))).into_response();
    };
    let Ok((config_home, _)) = dirs_from_state(&state) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "detail": "State lock error" }))).into_response();
    };
    let cfg_opt = find_provider_config(&config_home, provider_id);

    if let Some(cfg) = cfg_opt {
        if is_real_webdav(&cfg) {
            return match propfind_xml(&cfg, &clean_path, "1", WEBDAV_PROBE_TIMEOUT).await {
                Ok(xml) => {
                    let files = parse_webdav_multistatus(&xml, &cfg.url, &clean_path);
                    Json(json!({
                        "current_path": clean_path,
                        "files": files,
                        "error": null,
                        "offline": false,
                    }))
                    .into_response()
                }
                Err(err) => {
                    let offline = err.offline();
                    let message = match &err {
                        WebdavError::Offline(msg) => format!("Network check: {msg}"),
                        WebdavError::Http(_, msg) => msg.clone(),
                    };
                    Json(json!({
                        "current_path": clean_path,
                        "files": [],
                        "error": message,
                        "offline": offline,
                    }))
                    .into_response()
                }
            };
        }
    }

    Json(json!({
        "current_path": clean_path,
        "files": demo_browse_files(&clean_path),
        "error": null,
        "offline": false,
    }))
    .into_response()
}

/// Stream one remote WebDAV file atomically into `dest_dir/filename`.
async fn download_remote(
    cfg: &CloudConfigStored,
    clean_remote: &str,
    filename: &str,
    dest_dir: &Path,
) -> Value {
    if let Err(e) = tokio::fs::create_dir_all(dest_dir).await {
        return json!({
            "success": false,
            "filename": filename,
            "size": 0,
            "message": format!("Failed to prepare destination folder: {e}"),
            "offline": false,
        });
    }
    let target_url = join_webdav_url(&cfg.url, clean_remote);
    let client = match reqwest::Client::builder()
        .connect_timeout(CLOUD_CONNECT_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return json!({
                "success": false,
                "filename": filename,
                "size": 0,
                "message": format!("HTTP client init failed: {e}"),
                "offline": false,
            });
        }
    };
    let req_builder = apply_basic_auth(client.get(&target_url), cfg);
    let mut resp = match req_builder.send().await {
        Ok(r) => r,
        Err(err) => {
            let safe_err = redact_url_credentials(&err.to_string());
            return json!({
                "success": false,
                "filename": filename,
                "size": 0,
                "message": format!("Network check: {safe_err}"),
                "offline": true,
            });
        }
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return json!({
            "success": false,
            "filename": filename,
            "size": 0,
            "message": format!("Remote server returned HTTP {status}"),
            "offline": false,
        });
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_CLOUD_IMPORT_BYTES)
    {
        return json!({
            "success": false,
            "filename": filename,
            "size": 0,
            "message": "Remote file exceeds 2 GiB import limit",
            "offline": false,
        });
    }
    let seq = IMPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dest_dir.join(format!(".cloud_import.{}.{seq}.tmp", std::process::id()));
    let mut file = match tokio::fs::File::create(&tmp_path).await {
        Ok(f) => f,
        Err(e) => {
            return json!({
                "success": false,
                "filename": filename,
                "size": 0,
                "message": format!("Failed to create upload file: {e}"),
                "offline": false,
            });
        }
    };
    let mut written: u64 = 0;
    loop {
        let chunk_res = match tokio::time::timeout(CLOUD_CHUNK_IDLE_TIMEOUT, resp.chunk()).await {
            Ok(r) => r,
            Err(_) => {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return json!({
                    "success": false,
                    "filename": filename,
                    "size": 0,
                    "message": "Download timed out waiting for remote server",
                    "offline": true,
                });
            }
        };
        match chunk_res {
            Ok(Some(chunk)) => {
                let next_written = written.saturating_add(chunk.len() as u64);
                if next_written > MAX_CLOUD_IMPORT_BYTES {
                    drop(file);
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return json!({
                        "success": false,
                        "filename": filename,
                        "size": 0,
                        "message": "Remote file exceeds 2 GiB import limit",
                        "offline": false,
                    });
                }
                if let Err(e) = file.write_all(&chunk).await {
                    drop(file);
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return json!({
                        "success": false,
                        "filename": filename,
                        "size": 0,
                        "message": format!("Disk write error: {e}"),
                        "offline": false,
                    });
                }
                written = next_written;
            }
            Ok(None) => break,
            Err(err) => {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp_path).await;
                let safe_err = redact_url_credentials(&err.to_string());
                return json!({
                    "success": false,
                    "filename": filename,
                    "size": 0,
                    "message": format!("Download interrupted: {safe_err}"),
                    "offline": true,
                });
            }
        }
    }
    let _ = file.flush().await;
    drop(file);
    let dest_path = dest_dir.join(filename);
    if let Err(e) = tokio::fs::rename(&tmp_path, &dest_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return json!({
            "success": false,
            "filename": filename,
            "size": 0,
            "message": format!("Failed to finalize imported file: {e}"),
            "offline": false,
        });
    }
    json!({
        "success": true,
        "filename": filename,
        "size": written,
        "local_path": dest_path.to_string_lossy(),
        "remote_path": clean_remote,
        "message": format!("Successfully imported '{filename}' to local media library"),
        "offline": false,
    })
}

/// `POST /api/cloud/import`: streams remote WebDAV file atomically into `dirs.uploads` (safe filename guarded).
/// Demo placeholder is only created when URL is empty or provider is non-WebDAV.
pub async fn import_remote(
    State(state): State<AppState>,
    Json(req): Json<CloudImportRequest>,
) -> Response {
    let Ok(provider_id) = valid_provider_id(&req.provider) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "success": false, "message": "Invalid provider" }))).into_response();
    };
    let Ok(clean_remote) = clean_remote_path(&req.remote_path) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "success": false, "message": "Invalid remote path" }))).into_response();
    };
    let raw_name = clean_remote.rsplit('/').next().unwrap_or("");
    let Ok(filename) = safe_filename(raw_name) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "success": false, "message": "Invalid filename" }))).into_response();
    };
    let Ok((config_home, uploads_dir)) = dirs_from_state(&state) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "success": false, "message": "State lock error" }))).into_response();
    };
    let Ok(dest_path) = safe_resolve(&uploads_dir, &filename) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "success": false, "message": "Invalid target path" }))).into_response();
    };
    let Some(cfg) = find_provider_config(&config_home, provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": format!("Provider '{provider_id}' not configured") })),
        )
            .into_response();
    };

    if is_real_webdav(&cfg) {
        let result = download_remote(&cfg, &clean_remote, &filename, &uploads_dir).await;
        return Json(result).into_response();
    }

    // Demo profile fallback (only when URL is empty or provider is non-WebDAV).
    if !dest_path.exists() {
        let _ = fs::create_dir_all(&uploads_dir);
        let placeholder = b"FastMojoApp Cloud Remote Placeholder";
        if atomic_write(&dest_path, placeholder).is_err() {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "message": "Failed to write placeholder", "offline": false })),
            )
                .into_response();
        }
    }
    let size = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
    Json(json!({
        "success": true,
        "filename": filename,
        "size": size,
        "local_path": dest_path.to_string_lossy(),
        "message": format!("Successfully imported '{filename}' from {provider_id} to local media library"),
        "offline": false,
    }))
    .into_response()
}

// ============================================================================
// NAS roots & virtual `nas://<provider>/...` browsing
// ============================================================================

/// Enabled WebDAV profiles surfaced as `kind: "nas"` roots in `/api/fs/roots`.
pub fn nas_share_roots(config_home: &Path) -> Vec<Value> {
    let configs = match CLOUD_CFG_LOCK.lock() {
        Ok(_guard) => load_raw_configs(config_home),
        Err(_) => load_raw_configs(config_home),
    };
    let mut out = Vec::new();
    for cfg in configs {
        if !cfg.config_type.eq_ignore_ascii_case("webdav")
            || !cfg.enabled
            || cfg.url.trim().is_empty()
        {
            continue;
        }
        let Ok(provider) = valid_provider_id(&cfg.provider) else {
            continue;
        };
        let name = if cfg.name.trim().is_empty() {
            provider.to_string()
        } else {
            cfg.name.clone()
        };
        out.push(json!({
            "id": format!("nas:{provider}"),
            "name": name,
            "path": format!("nas://{provider}/"),
            "kind": "nas",
        }));
    }
    out
}

/// Parses `nas://<provider>/<remote path>` into `(provider, remote_path, virtual_path)`.
pub fn parse_nas_path(raw: &str) -> Result<(String, String, String), (StatusCode, String)> {
    if raw.contains('\0') {
        return Err((StatusCode::BAD_REQUEST, "Invalid NAS path".to_string()));
    }
    let text = raw.trim();
    if !text.to_ascii_lowercase().starts_with("nas://") {
        return Err((StatusCode::BAD_REQUEST, "Invalid NAS path".to_string()));
    }
    let rest = &text[6..];
    if rest.contains("::") {
        return Err((
            StatusCode::BAD_REQUEST,
            "Archive browsing is not supported on NAS shares".to_string(),
        ));
    }
    let (provider_raw, tail) = match rest.split_once('/') {
        Some((p, t)) => (p, t),
        None => (rest, ""),
    };
    let Ok(provider) = valid_provider_id(provider_raw) else {
        return Err((StatusCode::BAD_REQUEST, "Invalid NAS provider".to_string()));
    };
    let mut segs: Vec<&str> = Vec::new();
    let normalized_tail = tail.replace('\\', "/");
    for seg in normalized_tail.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err((StatusCode::BAD_REQUEST, "Invalid NAS path traversal".to_string()));
        }
        segs.push(seg);
    }
    let remote = if segs.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", segs.join("/"))
    };
    let vpath = if remote == "/" {
        format!("nas://{provider}/")
    } else {
        format!("nas://{provider}{remote}")
    };
    Ok((provider.to_string(), remote, vpath))
}

fn nas_virtual_path(provider: &str, remote_path: &str) -> Result<String, (StatusCode, String)> {
    let remote = clean_remote_path(remote_path)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid NAS path".to_string()))?;
    Ok(if remote == "/" {
        format!("nas://{provider}/")
    } else {
        format!("nas://{provider}{remote}")
    })
}

fn nas_config(config_home: &Path, provider: &str) -> Result<CloudConfigStored, (StatusCode, String)> {
    let Some(cfg) = find_provider_config(config_home, provider) else {
        return Err((
            StatusCode::NOT_FOUND,
            format!("NAS share '{provider}' not configured"),
        ));
    };
    if !cfg.config_type.eq_ignore_ascii_case("webdav") {
        return Err((StatusCode::BAD_REQUEST, "Provider is not a WebDAV NAS".to_string()));
    }
    if cfg.url.trim().is_empty() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "NAS offline: WebDAV URL is empty".to_string()));
    }
    Ok(cfg)
}

fn map_nas_propfind_error(_provider: &str, err: WebdavError) -> (StatusCode, String) {
    match err {
        WebdavError::Offline(msg) => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("NAS offline: {msg}"),
        ),
        WebdavError::Http(404, _) => (
            StatusCode::NOT_FOUND,
            "Folder not found on NAS".to_string(),
        ),
        WebdavError::Http(_, msg) => (StatusCode::BAD_GATEWAY, format!("NAS error: {msg}")),
    }
}

async fn nas_browse_files(
    cfg: &CloudConfigStored,
    remote_path: &str,
) -> Result<Vec<RemoteFileEntry>, (StatusCode, String)> {
    let xml = propfind_xml(cfg, remote_path, "1", WEBDAV_PROBE_TIMEOUT)
        .await
        .map_err(|err| map_nas_propfind_error("", err))?;
    if !multistatus_target_is_dir(&xml, &cfg.url, remote_path) {
        return Err((StatusCode::BAD_REQUEST, "Path is not a directory".to_string()));
    }
    Ok(parse_webdav_multistatus(&xml, &cfg.url, remote_path))
}

fn parse_remote_modified_ms(value: &str) -> u64 {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
        return dt.timestamp_millis().max(0) as u64;
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%SZ", "%Y-%m-%d %H:%M"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, fmt) {
            return naive.and_utc().timestamp_millis().max(0) as u64;
        }
    }
    0
}

fn nas_fs_entry(provider: &str, item: &RemoteFileEntry) -> Result<crate::fs_manager::FsEntry, (StatusCode, String)> {
    let vpath = nas_virtual_path(provider, &item.path)?;
    let is_dir = item.is_dir;
    let name = item.name.clone();
    let ext = if is_dir {
        String::new()
    } else {
        Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    let modified_ms = parse_remote_modified_ms(&item.modified);
    let mime = crate::fs_manager::mime_for(Path::new(&name), is_dir).to_string();
    Ok(crate::fs_manager::FsEntry {
        id: vpath.clone(),
        path: vpath,
        name: name.clone(),
        is_dir,
        is_symlink: false,
        size: if is_dir { 0 } else { item.size },
        child_count: 0,
        modified_ms,
        created_ms: modified_ms,
        ext,
        kind: crate::fs_manager::entry_kind(&name, is_dir).to_string(),
        mime,
        hidden: name.starts_with('.'),
        readonly: false,
    })
}

fn sort_nas_entries(entries: &mut [crate::fs_manager::FsEntry], sort: &str, order: &str) {
    let key = sort.to_ascii_lowercase();
    let descending = order.eq_ignore_ascii_case("desc");
    let cmp = |a: &crate::fs_manager::FsEntry, b: &crate::fs_manager::FsEntry| -> std::cmp::Ordering {
        let ord = match key.as_str() {
            "size" => a.size.cmp(&b.size),
            "modified" => a.modified_ms.cmp(&b.modified_ms),
            "type" | "kind" => a
                .ext
                .cmp(&b.ext)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        if descending { ord.reverse() } else { ord }
    };
    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => cmp(a, b),
    });
}

/// `GET /api/fs/list` for virtual `nas://<provider>/...` paths (async WebDAV PROPFIND).
pub async fn list_nas_directory(
    config_home: &Path,
    raw_path: &str,
    sort: &str,
    order: &str,
    show_hidden: bool,
    cursor: Option<&str>,
    limit: usize,
) -> Result<Value, (StatusCode, String)> {
    let (provider, remote, vpath) = parse_nas_path(raw_path)?;
    let cfg = nas_config(config_home, &provider)?;
    let files = nas_browse_files(&cfg, &remote).await?;
    let mut entries: Vec<crate::fs_manager::FsEntry> = Vec::new();
    for item in &files {
        if item.name == ".." {
            continue;
        }
        if !show_hidden && item.name.starts_with('.') {
            continue;
        }
        entries.push(nas_fs_entry(&provider, item)?);
    }
    let offset = match cursor {
        Some(c) if !c.trim().is_empty() => c
            .trim()
            .parse::<usize>()
            .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid cursor".to_string()))?,
        _ => 0,
    };
    let sort_key = if sort.trim().is_empty() {
        "name".to_string()
    } else {
        sort.trim().to_ascii_lowercase()
    };
    let descending = order.eq_ignore_ascii_case("desc");
    sort_nas_entries(&mut entries, &sort_key, order);
    let base_limit = if limit == 0 { 500 } else { limit };
    let lim = base_limit.clamp(1, crate::fs_manager::MAX_LIST_LIMIT);
    let total = entries.len();
    let page: Vec<crate::fs_manager::FsEntry> = entries.into_iter().skip(offset).take(lim).collect();
    let next_cursor = if offset.saturating_add(lim) < total {
        Some((offset + lim).to_string())
    } else {
        None
    };
    let parent_v = if remote != "/" {
        let parts: Vec<&str> = remote.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
        let parent_remote = if parts.len() > 1 {
            format!("/{}", parts[..parts.len() - 1].join("/"))
        } else {
            "/".to_string()
        };
        Some(if parent_remote == "/" {
            format!("nas://{provider}/")
        } else {
            format!("nas://{provider}{parent_remote}")
        })
    } else {
        None
    };
    let nas_name = if cfg.name.trim().is_empty() {
        provider.clone()
    } else {
        cfg.name.clone()
    };
    Ok(json!({
        "path": vpath,
        "parent": parent_v,
        "entries": page,
        "total": total,
        "next_cursor": next_cursor,
        "sort": sort_key,
        "order": if descending { "desc" } else { "asc" },
        "offline": false,
        "nas": provider,
        "nas_name": nas_name,
    }))
}

/// `GET /api/fs/stat` for virtual `nas://<provider>/...` paths.
pub async fn stat_nas_path(
    config_home: &Path,
    raw_path: &str,
    recursive: bool,
) -> Result<Value, (StatusCode, String)> {
    let (provider, remote, vpath) = parse_nas_path(raw_path)?;
    let cfg = nas_config(config_home, &provider)?;
    let entry: crate::fs_manager::FsEntry;
    if remote == "/" {
        if let Err(err) = propfind_xml(&cfg, "/", "0", WEBDAV_PROBE_TIMEOUT).await {
            return Err(map_nas_propfind_error(&provider, err));
        }
        let nas_name = if cfg.name.trim().is_empty() {
            provider.clone()
        } else {
            cfg.name.clone()
        };
        entry = crate::fs_manager::FsEntry {
            id: vpath.clone(),
            path: vpath.clone(),
            name: nas_name,
            is_dir: true,
            is_symlink: false,
            size: 0,
            child_count: 0,
            modified_ms: 0,
            created_ms: 0,
            ext: String::new(),
            kind: "folder".to_string(),
            mime: "inode/directory".to_string(),
            hidden: false,
            readonly: false,
        };
    } else {
        let parts: Vec<&str> = remote.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
        let parent_remote = if parts.len() > 1 {
            format!("/{}", parts[..parts.len() - 1].join("/"))
        } else {
            "/".to_string()
        };
        let files = nas_browse_files(&cfg, &parent_remote).await?;
        let Some(target) = files.iter().find(|item| item.path == remote) else {
            return Err((StatusCode::NOT_FOUND, "Path not found on NAS".to_string()));
        };
        entry = nas_fs_entry(&provider, target)?;
    }
    let modified_ms = entry.modified_ms;
    let mut value = serde_json::to_value(&entry)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Serialization failed".to_string()))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("child_count".into(), json!(0));
        obj.insert("recursive_size".into(), json!(false));
        obj.insert("accessed_ms".into(), json!(modified_ms));
    }
    let _ = recursive;
    Ok(value)
}

/// `GET /api/fs/raw` for virtual `nas://<provider>/...` file paths (WebDAV GET pass-through).
pub async fn nas_raw_response(
    config_home: &Path,
    raw_path: &str,
    req_headers: &HeaderMap,
) -> Response {
    let (provider, remote, _) = match parse_nas_path(raw_path) {
        Ok(v) => v,
        Err((st, msg)) => return (st, Json(json!({ "detail": msg }))).into_response(),
    };
    if remote == "/" || remote.ends_with('/') {
        return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Path is not a file" }))).into_response();
    }
    let cfg = match nas_config(config_home, &provider) {
        Ok(c) => c,
        Err((st, msg)) => return (st, Json(json!({ "detail": msg }))).into_response(),
    };
    let target_url = join_webdav_url(&cfg.url, &remote);
    let client = match reqwest::Client::builder()
        .connect_timeout(CLOUD_CONNECT_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "detail": format!("NAS error: HTTP client init failed: {e}") })),
            )
                .into_response();
        }
    };
    let mut req = apply_basic_auth(client.get(&target_url), &cfg);
    if let Some(range) = req_headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        req = req.header(header::RANGE, range);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let safe_err = redact_url_credentials(&err.to_string());
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "detail": format!("NAS offline: {safe_err}") })),
            )
                .into_response();
        }
    };
    let status = resp.status().as_u16();
    if status == 404 {
        return (StatusCode::NOT_FOUND, Json(json!({ "detail": "File not found" }))).into_response();
    }
    if status != 200 && status != 206 {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "detail": format!("Remote server returned HTTP {status}") })),
        )
            .into_response();
    }
    let filename = remote.rsplit('/').next().unwrap_or("");
    let media_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| crate::fs_manager::mime_for(Path::new(filename), false).to_string());
    let accept_ranges = resp
        .headers()
        .get(header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("bytes")
        .to_string();
    let content_length = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let content_range = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    tokio::spawn(async move {
        let mut resp = resp;
        loop {
            match tokio::time::timeout(CLOUD_CHUNK_IDLE_TIMEOUT, resp.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    if tx.send(Ok(Bytes::from(chunk))).await.is_err() {
                        break;
                    }
                }
                _ => break,
            }
        }
    });
    let stream = ReceiverStream::new(rx);
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .header(header::ACCEPT_RANGES, accept_ranges)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_TYPE, media_type);
    if let Some(len) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, len);
    }
    if let Some(cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Failed to build response").into_response())
}

/// `GET /api/fs/text` for virtual `nas://<provider>/...` text preview.
pub async fn nas_text_preview(
    config_home: &Path,
    raw_path: &str,
    max_bytes: usize,
) -> Result<Value, (StatusCode, String)> {
    let (provider, remote, _) = parse_nas_path(raw_path)?;
    if remote == "/" || remote.ends_with('/') {
        return Err((StatusCode::BAD_REQUEST, "Path is not a file".to_string()));
    }
    let cfg = nas_config(config_home, &provider)?;
    let max_bytes = max_bytes.clamp(1024, 2_000_000);
    let target_url = join_webdav_url(&cfg.url, &remote);
    let client = reqwest::Client::builder()
        .connect_timeout(CLOUD_CONNECT_TIMEOUT)
        .build()
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("NAS error: HTTP client init failed: {e}")))?;
    let req = apply_basic_auth(client.get(&target_url), &cfg);
    let mut resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let safe_err = redact_url_credentials(&err.to_string());
            return Err((StatusCode::SERVICE_UNAVAILABLE, format!("NAS offline: {safe_err}")));
        }
    };
    let status = resp.status().as_u16();
    if status == 404 {
        return Err((StatusCode::NOT_FOUND, "File not found".to_string()));
    }
    if !(200..300).contains(&status) {
        return Err((StatusCode::BAD_GATEWAY, format!("Remote server returned HTTP {status}")));
    }
    // Capture the declared size before the body is consumed: `Response::content_length()`
    // reports the *remaining* body length, which is zero once the stream is drained.
    let content_length = resp.content_length();
    let mut data: Vec<u8> = Vec::new();
    loop {
        let need = max_bytes.saturating_add(1).saturating_sub(data.len());
        if need == 0 {
            break;
        }
        let chunk_res = match tokio::time::timeout(CLOUD_CHUNK_IDLE_TIMEOUT, resp.chunk()).await {
            Ok(r) => r,
            Err(_) => {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "NAS offline: read timed out".to_string(),
                ));
            }
        };
        match chunk_res {
            Ok(Some(chunk)) => {
                let take = chunk.len().min(need);
                data.extend_from_slice(&chunk[..take]);
                if data.len() >= max_bytes + 1 {
                    break;
                }
            }
            Ok(None) => break,
            Err(err) => {
                let safe_err = redact_url_credentials(&err.to_string());
                return Err((StatusCode::SERVICE_UNAVAILABLE, format!("NAS offline: {safe_err}")));
            }
        }
    }
    let total_size = content_length.unwrap_or(data.len() as u64);
    let truncated = data.len() > max_bytes || total_size > data.len() as u64;
    let head = &data[..data.len().min(max_bytes)];
    let binary = head.iter().take(4096).any(|b| *b == 0);
    let content = if binary {
        String::new()
    } else {
        String::from_utf8_lossy(head).trim_start_matches('\u{feff}').to_string()
    };
    let filename = remote.rsplit('/').next().unwrap_or("");
    let mime = crate::fs_manager::mime_for(Path::new(filename), false).to_string();
    Ok(json!({
        "path": raw_path,
        "name": filename,
        "size": total_size,
        "truncated": truncated,
        "binary": binary,
        "content": content,
        "mime": mime,
    }))
}

// ============================================================================
// Bounded concurrent small-file transfer queue
// ============================================================================

fn valid_local_path(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let candidate = PathBuf::from(raw);
    if !candidate.is_absolute() {
        return None;
    }
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return None;
    }
    Some(candidate)
}

fn remote_basename(clean_remote: &str) -> Option<String> {
    let name = clean_remote.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') || name.contains('\0') {
        None
    } else {
        Some(name.to_string())
    }
}

fn transfer_failure(message: &str, filename: &str, remote_path: &str, offline: bool) -> Value {
    json!({
        "success": false,
        "filename": filename,
        "size": 0,
        "remote_path": remote_path,
        "message": message,
        "offline": offline,
    })
}

async fn upload_remote(
    cfg: &CloudConfigStored,
    local_path: &Path,
    clean_remote: &str,
) -> Value {
    let filename = clean_remote.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    let meta = match tokio::fs::metadata(local_path).await {
        Ok(m) => m,
        Err(e) => {
            return json!({
                "success": false,
                "filename": filename,
                "size": 0,
                "remote_path": clean_remote,
                "message": format!("Local file unavailable: {e}"),
                "offline": false,
            });
        }
    };
    if !meta.is_file() {
        return transfer_failure("Local path is not a file", &filename, clean_remote, false);
    }
    let size = meta.len();
    if size > MAX_CLOUD_UPLOAD_BYTES {
        return transfer_failure("File exceeds 256 MiB upload queue limit", &filename, clean_remote, false);
    }
    let target_url = join_webdav_url(&cfg.url, clean_remote);
    let client = match reqwest::Client::builder()
        .connect_timeout(CLOUD_CONNECT_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return transfer_failure(
                &format!("HTTP client init failed: {e}"),
                &filename,
                clean_remote,
                false,
            );
        }
    };
    let data = match tokio::fs::read(local_path).await {
        Ok(d) => d,
        Err(e) => {
            return json!({
                "success": false,
                "filename": filename,
                "size": 0,
                "remote_path": clean_remote,
                "message": format!("Failed reading local file: {e}"),
                "offline": false,
            });
        }
    };
    let content_type = crate::fs_manager::mime_for(local_path, false).to_string();
    let body = reqwest::Body::from(data);
    let req = apply_basic_auth(client.put(&target_url), cfg)
        .header(header::CONTENT_LENGTH, size.to_string())
        .header(header::CONTENT_TYPE, content_type)
        .body(body);
    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if matches!(status, 200 | 201 | 204) {
                json!({
                    "success": true,
                    "filename": filename,
                    "size": size,
                    "local_path": local_path.to_string_lossy(),
                    "remote_path": clean_remote,
                    "message": format!("Uploaded '{filename}'"),
                    "offline": false,
                })
            } else {
                json!({
                    "success": false,
                    "filename": filename,
                    "size": 0,
                    "remote_path": clean_remote,
                    "message": format!("Remote server returned HTTP {status}"),
                    "offline": false,
                })
            }
        }
        Err(err) => {
            let safe_err = redact_url_credentials(&err.to_string());
            json!({
                "success": false,
                "filename": filename,
                "size": 0,
                "remote_path": clean_remote,
                "message": format!("Network check: {safe_err}"),
                "offline": true,
            })
        }
    }
}

fn json_string_field(item: &Value, key: &str) -> Option<String> {
    match item.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

async fn run_transfer_item(
    cfg: &CloudConfigStored,
    direction: &str,
    item: &Value,
    uploads_dir: &Path,
) -> Value {
    if direction == "download" {
        let remote_raw: Option<String> = match item {
            Value::String(s) => Some(s.clone()),
            Value::Object(_) => json_string_field(item, "remote_path"),
            _ => return transfer_failure("Invalid transfer item", "", "", false),
        };
        let clean_remote = match clean_remote_path(remote_raw.as_deref().unwrap_or("")) {
            Ok(p) => p,
            Err(_) => return transfer_failure("Invalid remote path", "", "", false),
        };
        let Some(filename) = remote_basename(&clean_remote) else {
            return transfer_failure("Invalid filename", "", &clean_remote, false);
        };
        let mut dest_dir = uploads_dir.to_path_buf();
        if let Some(dest_val) = item.get("dest") {
            let dest_str = match dest_val {
                Value::String(s) if !s.is_empty() => s.clone(),
                Value::Null => String::new(),
                Value::String(_) => String::new(),
                _ => dest_val.to_string(),
            };
            if !dest_str.is_empty() {
                let Some(candidate) = valid_local_path(&dest_str) else {
                    return transfer_failure("Invalid destination folder", &filename, &clean_remote, false);
                };
                dest_dir = candidate;
            }
        }
        if !is_real_webdav(cfg) {
            return transfer_failure(
                "Provider is not a configured WebDAV NAS",
                &filename,
                &clean_remote,
                false,
            );
        }
        let mut res = download_remote(cfg, &clean_remote, &filename, &dest_dir).await;
        if let Some(obj) = res.as_object_mut() {
            obj.entry("remote_path".to_string())
                .or_insert_with(|| json!(&clean_remote));
        }
        return res;
    }

    // upload
    if !item.is_object() {
        return transfer_failure("Upload items require local_path", "", "", false);
    }
    let local_raw = json_string_field(item, "local_path").unwrap_or_default();
    let remote_raw = json_string_field(item, "remote_path")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            format!(
                "/{}",
                Path::new(&local_raw)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
            )
        });
    let clean_remote = match clean_remote_path(&remote_raw) {
        Ok(p) => p,
        Err(_) => return transfer_failure("Invalid remote path", "", "", false),
    };
    let Some(filename) = remote_basename(&clean_remote) else {
        return transfer_failure("Invalid filename", "", &clean_remote, false);
    };
    let Some(local_candidate) = valid_local_path(&local_raw) else {
        return transfer_failure("Invalid local path", &filename, &clean_remote, false);
    };
    if !is_real_webdav(cfg) {
        return transfer_failure(
            "Provider is not a configured WebDAV NAS",
            &filename,
            &clean_remote,
            false,
        );
    }
    upload_remote(cfg, &local_candidate, &clean_remote).await
}

/// `POST /api/cloud/transfer`: bounded concurrent small-file WebDAV upload/download queue.
pub async fn transfer_batch(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let provider_raw = payload.get("provider").and_then(Value::as_str).unwrap_or("");
    let Ok(provider_id) = valid_provider_id(provider_raw) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Invalid provider" }))).into_response();
    };
    let direction = payload
        .get("direction")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if direction != "download" && direction != "upload" {
        return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Invalid transfer direction" }))).into_response();
    }
    let items = match payload.get("items") {
        Some(Value::Array(arr)) => arr.clone(),
        _ => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Items must be a list" }))).into_response();
        }
    };
    if items.len() > CLOUD_TRANSFER_ITEM_LIMIT {
        return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Too many transfer items" }))).into_response();
    }
    let Ok((config_home, uploads_dir)) = dirs_from_state(&state) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "detail": "State lock error" }))).into_response();
    };
    let Some(cfg) = find_provider_config(&config_home, provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": format!("Provider '{provider_id}' not configured") })),
        )
            .into_response();
    };
    let requested_workers = match payload.get("concurrency") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(CLOUD_TRANSFER_MAX_WORKERS as u64) as usize,
        Some(Value::String(s)) => s.trim().parse::<usize>().unwrap_or(CLOUD_TRANSFER_MAX_WORKERS),
        _ => CLOUD_TRANSFER_MAX_WORKERS,
    };
    let workers = if requested_workers == 0 {
        CLOUD_TRANSFER_MAX_WORKERS
    } else {
        requested_workers.min(CLOUD_TRANSFER_MAX_WORKERS)
    };

    let semaphore = Arc::new(tokio::sync::Semaphore::new(workers));
    let mut set = tokio::task::JoinSet::new();
    for (idx, item) in items.iter().cloned().enumerate() {
        let sem = semaphore.clone();
        let cfg_clone = cfg.clone();
        let direction_clone = direction.clone();
        let uploads_clone = uploads_dir.clone();
        set.spawn(async move {
            let _permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => return (idx, transfer_failure("Transfer worker unavailable", "", "", false)),
            };
            (idx, run_transfer_item(&cfg_clone, &direction_clone, &item, &uploads_clone).await)
        });
    }
    let mut indexed: Vec<(usize, Value)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(pair) => indexed.push(pair),
            Err(_) => {
                let idx = indexed.len();
                indexed.push((idx, transfer_failure("Transfer worker failed", "", "", false)));
            }
        }
    }
    indexed.sort_by_key(|(idx, _)| *idx);
    let results: Vec<Value> = indexed.into_iter().map(|(_, v)| v).collect();
    let succeeded = results
        .iter()
        .filter(|r| r.get("success").and_then(Value::as_bool).unwrap_or(false))
        .count();
    let failed = results.len().saturating_sub(succeeded);
    let offline = results
        .iter()
        .any(|r| r.get("offline").and_then(Value::as_bool).unwrap_or(false));
    Json(json!({
        "success": failed == 0,
        "provider": provider_id,
        "direction": direction,
        "total": results.len(),
        "succeeded": succeeded,
        "failed": failed,
        "offline": offline,
        "results": results,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_url_credentials_strips_userinfo_and_preserves_host_and_query() {
        assert_eq!(
            redact_url_credentials("error sending request for url (http://alice:s3cr3t@192.168.1.10:8080/dav)"),
            "error sending request for url (http://***@192.168.1.10:8080/dav)"
        );
        assert_eq!(
            redact_url_credentials("https://u:p@ss@nas.local:8443/media/clip.mp4"),
            "https://***@nas.local:8443/media/clip.mp4"
        );
        assert_eq!(
            redact_url_credentials("failed http://token@host.local/dav"),
            "failed http://***@host.local/dav"
        );
        assert_eq!(
            redact_url_credentials("http://host.local/path?email=a@b.com"),
            "http://host.local/path?email=a@b.com"
        );
    }

    #[test]
    fn webdav_multistatus_parser_handles_prefixed_and_unprefixed_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <D:multistatus xmlns:D="DAV:">
          <D:response>
            <D:href>/dav/</D:href>
            <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
          </D:response>
          <D:response>
            <D:href>/dav/Movies/</D:href>
            <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
          </D:response>
          <d:response xmlns:d="DAV:">
            <d:href>/dav/Sample%20Clip.mp4</d:href>
            <d:propstat><d:prop>
              <d:resourcetype/>
              <d:getcontentlength>1234</d:getcontentlength>
              <d:getlastmodified>Mon, 14 Dec 2026 06:00:00 GMT</d:getlastmodified>
            </d:prop></d:propstat>
          </d:response>
        </D:multistatus>"#;
        let files = parse_webdav_multistatus(xml, "http://127.0.0.1:8080/dav", "/");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "Movies");
        assert!(files[0].is_dir);
        assert_eq!(files[1].name, "Sample Clip.mp4");
        assert_eq!(files[1].size, 1234);
        assert_eq!(files[1].file_type, "video");
    }
}
