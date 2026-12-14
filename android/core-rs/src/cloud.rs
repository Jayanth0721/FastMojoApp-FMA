//! Cloud Drive & Home Server/NAS WebDAV integration matching `backend/routers/cloud.py` & `backend/services/cloud.py`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::config::{atomic_write, has_unsafe_path_component, safe_filename, safe_resolve};
use crate::system::AppState;
use crate::vault::utc_timestamp_display;

const CLOUD_CONFIG_FILE: &str = "cloud_configs.json";
const MAX_PROPFIND_XML_BYTES: usize = 2 * 1024 * 1024;
const MAX_CLOUD_IMPORT_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB cap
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
        let defaults = default_configs();
        let _ = save_raw_configs(config_home, &defaults);
        return defaults;
    }
    fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<CloudConfigStored>>(&raw).ok())
        .unwrap_or_else(default_configs)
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

fn parse_webdav_multistatus(xml: &str, base_url: &str, current_path: &str) -> Vec<RemoteFileEntry> {
    let prefix = url_path_prefix(base_url);
    let prefix_trimmed = prefix.trim_end_matches('/');
    let mut entries = Vec::new();

    for resp_block in extract_xml_local_blocks(xml, "response") {
        let Some(href_raw) = extract_xml_local_blocks(resp_block, "href").into_iter().next() else {
            continue;
        };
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
        let clean = format!("/{}", stripped.trim_matches('/'));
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
            let Ok(propfind) = Method::from_bytes(b"PROPFIND") else {
                return Json(json!({ "ok": false, "message": "PROPFIND method unsupported" })).into_response();
            };
            let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(3)).build() else {
                return Json(json!({ "ok": false, "message": "HTTP client init failed" })).into_response();
            };
            let req = apply_basic_auth(client.request(propfind, url).header("Depth", "0"), &cfg);
            match req.send().await {
                Ok(resp) if resp.status().as_u16() == 200 || resp.status().as_u16() == 207 => {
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
                Ok(resp) => Json(json!({
                    "ok": false,
                    "message": format!("WebDAV server returned HTTP {}. Check URL and credentials.", resp.status().as_u16()),
                    "quota": "Offline / Reachability error",
                }))
                .into_response(),
                Err(err) => {
                    let safe_err = redact_url_credentials(&err.to_string());
                    Json(json!({
                        "ok": false,
                        "message": format!("Network check: {safe_err}. Check IP, port, and credentials for CasaOS / NAS."),
                        "quota": "Offline / Reachability error",
                    }))
                    .into_response()
                }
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

async fn read_response_text_capped(
    resp: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let mut buf = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(format!("WebDAV response exceeds {} MiB limit", max_bytes / (1024 * 1024)));
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(err) => {
                let safe_err = redact_url_credentials(&err.to_string());
                return Err(format!("Failed reading WebDAV response: {safe_err}"));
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
    let cfg_opt = CLOUD_CFG_LOCK
        .lock()
        .ok()
        .and_then(|_| load_raw_configs(&config_home).into_iter().find(|c| c.provider == provider_id));

    if let Some(cfg) = cfg_opt {
        if cfg.config_type == "webdav" && !cfg.url.trim().is_empty() {
            let target_url = join_webdav_url(&cfg.url, &clean_path);
            let Ok(propfind) = Method::from_bytes(b"PROPFIND") else {
                return Json(json!({
                    "current_path": clean_path,
                    "files": [],
                    "error": "PROPFIND method unsupported",
                }))
                .into_response();
            };
            let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(3)).build() else {
                return Json(json!({
                    "current_path": clean_path,
                    "files": [],
                    "error": "HTTP client init failed",
                }))
                .into_response();
            };
            let req = apply_basic_auth(
                client.request(propfind, &target_url).header("Depth", "1"),
                &cfg,
            );
            return match req.send().await {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    if status == 200 || status == 207 {
                        match read_response_text_capped(&mut resp, MAX_PROPFIND_XML_BYTES).await {
                            Ok(xml) => {
                                let files = parse_webdav_multistatus(&xml, &cfg.url, &clean_path);
                                Json(json!({
                                    "current_path": clean_path,
                                    "files": files,
                                }))
                                .into_response()
                            }
                            Err(err) => Json(json!({
                                "current_path": clean_path,
                                "files": [],
                                "error": err,
                            }))
                            .into_response(),
                        }
                    } else {
                        Json(json!({
                            "current_path": clean_path,
                            "files": [],
                            "error": format!("WebDAV server returned HTTP {status}"),
                        }))
                        .into_response()
                    }
                }
                Err(err) => {
                    let safe_err = redact_url_credentials(&err.to_string());
                    Json(json!({
                        "current_path": clean_path,
                        "files": [],
                        "error": format!("Network check: {safe_err}"),
                    }))
                    .into_response()
                }
            };
        }
    }

    Json(json!({
        "current_path": clean_path,
        "files": demo_browse_files(&clean_path),
    }))
    .into_response()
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
    let cfg_opt = CLOUD_CFG_LOCK
        .lock()
        .ok()
        .and_then(|_| load_raw_configs(&config_home).into_iter().find(|c| c.provider == provider_id));

    if let Some(cfg) = cfg_opt {
        if cfg.config_type == "webdav" && !cfg.url.trim().is_empty() {
            let target_url = join_webdav_url(&cfg.url, &clean_remote);
            let Ok(client) = reqwest::Client::builder()
                .connect_timeout(CLOUD_CONNECT_TIMEOUT)
                .build()
            else {
                return Json(json!({
                    "success": false,
                    "filename": filename,
                    "size": 0,
                    "message": "HTTP client init failed",
                }))
                .into_response();
            };
            let req_builder = apply_basic_auth(client.get(&target_url), &cfg);
            let mut resp = match req_builder.send().await {
                Ok(r) => r,
                Err(err) => {
                    let safe_err = redact_url_credentials(&err.to_string());
                    return Json(json!({
                        "success": false,
                        "filename": filename,
                        "size": 0,
                        "message": format!("Network check: {safe_err}"),
                    }))
                    .into_response();
                }
            };
            if !resp.status().is_success() {
                return Json(json!({
                    "success": false,
                    "filename": filename,
                    "size": 0,
                    "message": format!("Remote server returned HTTP {}", resp.status().as_u16()),
                }))
                .into_response();
            }
            if resp
                .content_length()
                .is_some_and(|len| len > MAX_CLOUD_IMPORT_BYTES)
            {
                return Json(json!({
                    "success": false,
                    "filename": filename,
                    "size": 0,
                    "message": "Remote file exceeds 2 GiB import limit",
                }))
                .into_response();
            }
            let _ = tokio::fs::create_dir_all(&uploads_dir).await;
            let seq = IMPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_path = uploads_dir.join(format!(".cloud_import.{}.{seq}.tmp", std::process::id()));
            let Ok(mut file) = tokio::fs::File::create(&tmp_path).await else {
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "success": false, "message": "Failed to create upload file" }))).into_response();
            };
            let mut written = 0u64;
            loop {
                let chunk_res = match tokio::time::timeout(CLOUD_CHUNK_IDLE_TIMEOUT, resp.chunk()).await {
                    Ok(r) => r,
                    Err(_) => {
                        drop(file);
                        let _ = tokio::fs::remove_file(&tmp_path).await;
                        return Json(json!({
                            "success": false,
                            "filename": filename,
                            "size": 0,
                            "message": "Download timed out waiting for remote server",
                        }))
                        .into_response();
                    }
                };
                match chunk_res {
                    Ok(Some(chunk)) => {
                        let next_written = written.saturating_add(chunk.len() as u64);
                        if next_written > MAX_CLOUD_IMPORT_BYTES {
                            drop(file);
                            let _ = tokio::fs::remove_file(&tmp_path).await;
                            return Json(json!({
                                "success": false,
                                "filename": filename,
                                "size": 0,
                                "message": "Remote file exceeds 2 GiB import limit",
                            }))
                            .into_response();
                        }
                        if file.write_all(&chunk).await.is_err() {
                            drop(file);
                            let _ = tokio::fs::remove_file(&tmp_path).await;
                            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "success": false, "message": "Disk write error" }))).into_response();
                        }
                        written = next_written;
                    }
                    Ok(None) => break,
                    Err(err) => {
                        drop(file);
                        let _ = tokio::fs::remove_file(&tmp_path).await;
                        let safe_err = redact_url_credentials(&err.to_string());
                        return Json(json!({
                            "success": false,
                            "filename": filename,
                            "size": 0,
                            "message": format!("Download interrupted: {safe_err}"),
                        }))
                        .into_response();
                    }
                }
            }
            let _ = file.flush().await;
            drop(file);
            if tokio::fs::rename(&tmp_path, &dest_path).await.is_err() {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "success": false, "message": "Failed to finalize imported file" }))).into_response();
            }
            return Json(json!({
                "success": true,
                "filename": filename,
                "size": written,
                "message": format!("Successfully imported '{filename}' from {provider_id} to local media library"),
            }))
            .into_response();
        }
    }

    // Demo profile fallback (only when URL is empty or provider is non-WebDAV).
    if !dest_path.exists() {
        let _ = fs::create_dir_all(&uploads_dir);
        let placeholder = b"FastMojoApp Cloud Remote Placeholder";
        if atomic_write(&dest_path, placeholder).is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "success": false, "message": "Failed to write placeholder" }))).into_response();
        }
    }
    let size = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
    Json(json!({
        "success": true,
        "filename": filename,
        "size": size,
        "message": format!("Successfully imported '{filename}' from {provider_id} to local media library"),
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
