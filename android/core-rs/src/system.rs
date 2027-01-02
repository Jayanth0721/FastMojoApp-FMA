//! Shared runtime state and system/health/storage/settings/projector handlers.

use std::convert::Infallible;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;
use tokio_util::io::ReaderStream;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::config::{
    has_unsafe_path_component, load_settings, save_settings, AppSettings, StorageConfig,
    StoragePermissions, WorkspaceDirs,
};

/// Callback invoked when Projector / Movie Party keep-awake state changes.
pub type KeepAwakeHook = Arc<dyn Fn(bool) + Send + Sync>;

/// Shared state injected into all Axum handlers and middleware.
#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<AppStateInner>,
}

pub struct AppStateInner {
    pub dirs: RwLock<WorkspaceDirs>,
    pub settings: RwLock<AppSettings>,
    pub projector_enabled: AtomicBool,
    pub manual_projector_enabled: AtomicBool,
    pub keep_awake_active: AtomicBool,
    pub lan_lock_enabled: AtomicBool,
    pub events_tx: broadcast::Sender<String>,
    pub keep_awake_hook: KeepAwakeHook,
    pub projector_sync_lock: Mutex<()>,
    pub local_ip: RwLock<String>,
    pub parties: crate::party::PartyRegistry,
    pub transfers: crate::transfer::TransferRegistry,
    pub convert_jobs: crate::convert_docs_media::ConvertJobQueue,
    pub pdf_ocr_hook: RwLock<Option<crate::pdf_core::PdfOcrHook>>,
    pub local_media_hook: RwLock<Option<crate::media::LocalMediaHook>>,
    pub local_media_mimes: RwLock<std::collections::HashMap<String, String>>,
    pub local_fs_folders: RwLock<std::collections::HashMap<String, PathBuf>>,
    pub local_fs_items: RwLock<std::collections::HashMap<String, (PathBuf, &'static str)>>,
}

impl AppState {
    /// Constructs a new `AppState` rooted at `config_home` with optional JNI keep-awake callback.
    pub fn new(
        config_home: PathBuf,
        web_dir: Option<PathBuf>,
        keep_awake_hook: Option<KeepAwakeHook>,
    ) -> std::io::Result<Self> {
        let dirs = WorkspaceDirs::new(config_home.clone(), web_dir)?;
        let settings = load_settings(&config_home);
        let (events_tx, _) = broadcast::channel(128);
        let hook = keep_awake_hook.unwrap_or_else(|| Arc::new(|_| {}));
        Ok(Self {
            inner: Arc::new(AppStateInner {
                dirs: RwLock::new(dirs),
                settings: RwLock::new(settings),
                projector_enabled: AtomicBool::new(false),
                manual_projector_enabled: AtomicBool::new(false),
                keep_awake_active: AtomicBool::new(false),
                lan_lock_enabled: AtomicBool::new(true),
                events_tx,
                keep_awake_hook: hook,
                projector_sync_lock: Mutex::new(()),
                local_ip: RwLock::new("127.0.0.1".to_string()),
                parties: crate::party::PartyRegistry::new(),
                transfers: crate::transfer::TransferRegistry::new(),
                convert_jobs: crate::convert_docs_media::ConvertJobQueue::new(),
                pdf_ocr_hook: RwLock::new(None),
                local_media_hook: RwLock::new(None),
                local_media_mimes: RwLock::new(std::collections::HashMap::new()),
                local_fs_folders: RwLock::new(std::collections::HashMap::new()),
                local_fs_items: RwLock::new(std::collections::HashMap::new()),
            }),
        })
    }

    /// Installs or clears the optional native OCR callback (e.g. Android ML Kit JNI bridge).
    pub fn set_pdf_ocr_hook(&self, hook: Option<crate::pdf_core::PdfOcrHook>) {
        if let Ok(mut guard) = self.inner.pdf_ocr_hook.write() {
            *guard = hook;
        }
    }

    /// Installs or clears the optional native local `MediaStore` folders/stream hook.
    pub fn set_local_media_hook(&self, hook: Option<crate::media::LocalMediaHook>) {
        if let Ok(mut guard) = self.inner.local_media_hook.write() {
            *guard = hook;
        }
    }

    /// Emits a desktop-parity JSON event frame on the `/api/events` SSE channel.
    pub fn emit_event(&self, event_type: &str, data: Value) {
        let msg = json!({
            "type": event_type,
            "ts": unix_iso_now(),
            "data": data,
        })
        .to_string();
        let _ = self.inner.events_tx.send(msg);
    }

    fn set_projector_state_locked(&self, enabled: bool, notify_hook: bool) {
        self.inner.projector_enabled.store(enabled, Ordering::SeqCst);
        self.inner.keep_awake_active.store(enabled, Ordering::SeqCst);
        if notify_hook {
            (self.inner.keep_awake_hook)(enabled);
        }
        self.emit_event("projector", json!({ "enabled": enabled }));
    }

    /// Updates projector keep-awake flags, optionally notifies the platform hook, and emits SSE event.
    pub fn set_projector_state(&self, enabled: bool, notify_hook: bool) {
        let _guard = self
            .inner
            .projector_sync_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.set_projector_state_locked(enabled, notify_hook);
    }

    /// Recomputes keep-awake state from manual projector flag OR any active Movie Party projector.
    pub fn sync_projector_keep_awake(&self) -> bool {
        let _guard = self
            .inner
            .projector_sync_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let needed = self.inner.manual_projector_enabled.load(Ordering::SeqCst)
            || self.inner.parties.any_active_projector();
        let current = self.inner.keep_awake_active.load(Ordering::SeqCst);
        if needed != current {
            self.set_projector_state_locked(needed, true);
        }
        needed
    }

    /// Clears manual and Movie Party projector flags from native notification Stop without hook recursion.
    pub fn clear_projector_from_native(&self) {
        let _guard = self
            .inner
            .projector_sync_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.inner
            .manual_projector_enabled
            .store(false, Ordering::SeqCst);
        self.inner.parties.clear_projector_modes();
        self.set_projector_state_locked(false, false);
    }

    /// Checks whether a remote client IP is permitted to access arbitrary non-stream workspace routes.
    pub fn is_lan_full_access(&self) -> bool {
        if !self.inner.lan_lock_enabled.load(Ordering::Relaxed) {
            return true;
        }
        self.inner
            .settings
            .read()
            .map(|s| s.lan_full_access)
            .unwrap_or(false)
    }
}

pub(crate) fn unix_iso_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    format!("{secs:.3}")
}

#[derive(Debug, Deserialize)]
pub struct StorageUpdateRequest {
    pub workspace_root: Option<String>,
    pub uploads: Option<String>,
    pub converted: Option<String>,
    pub vault: Option<String>,
    #[serde(default = "default_true")]
    pub create_missing: bool,
    pub setup_completed: Option<bool>,
    pub permissions: Option<StoragePermissions>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct ProjectorToggleRequest {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct HealthCapabilities {
    pub pdf_to_docx: bool,
    pub docx_to_pdf: bool,
    pub images: bool,
    pub text_to_pdf: bool,
    pub libreoffice: bool,
    pub ms_word: bool,
    pub ffmpeg: bool,
    pub spreadsheets: bool,
    pub ffprobe: bool,
    pub pillow: bool,
    pub pdf_editor: bool,
    pub ocr: bool,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub lan_ip: String,
    pub features: [&'static str; 3],
    pub capabilities: HealthCapabilities,
    pub storage: StorageConfig,
}

pub const APP_VERSION: &str = "0.9.105";
const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Jayanth0721/FastMojoApp-FMA/releases/latest";
const GITHUB_LATEST_RELEASE_PAGE: &str =
    "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest";
const UPDATE_CHECK_MAX_BYTES: usize = 512 * 1024;
const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) fn parse_version_tuple(raw: &str) -> Vec<u64> {
    let cleaned = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    let mut parts: Vec<u64> = cleaned
        .split('.')
        .filter_map(|seg| {
            let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
            (!digits.is_empty()).then(|| digits.parse::<u64>().ok()).flatten()
        })
        .collect();
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    if parts.is_empty() {
        vec![0]
    } else {
        parts
    }
}

pub(crate) fn is_newer_version(latest: &str, current: &str) -> bool {
    let mut lat = parse_version_tuple(latest);
    let mut cur = parse_version_tuple(current);
    let width = lat.len().max(cur.len());
    lat.resize(width, 0);
    cur.resize(width, 0);
    lat > cur
}

fn safe_https_url(url: &str, fallback: &str) -> String {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

pub(crate) fn build_update_payload(release: &Value, current_version: &str) -> Value {
    let platform_name = if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        std::env::consts::OS
    };
    build_update_payload_for(release, current_version, platform_name)
}

pub(crate) fn build_update_payload_for(
    release: &Value,
    current_version: &str,
    platform_name: &str,
) -> Value {
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let latest_version = {
        let stripped = tag.trim_start_matches(['v', 'V']);
        if stripped.is_empty() {
            current_version
        } else {
            stripped
        }
    };
    let release_url = safe_https_url(
        release.get("html_url").and_then(Value::as_str).unwrap_or(""),
        GITHUB_LATEST_RELEASE_PAGE,
    );
    let preferred_assets: &[&str] = if platform_name == "android" {
        &["fastmojoapp-android-arm64.apk", ".apk"]
    } else {
        &["fastmojoapp-setup.exe", "fastmojoapp-windows-x64.zip", ".exe"]
    };
    let mut chosen_name = String::new();
    let mut chosen_url = String::new();
    if let Some(assets) = release.get("assets").and_then(Value::as_array) {
        for want in preferred_assets {
            for asset in assets {
                let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
                let dl = asset
                    .get("browser_download_url")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let low = name.to_ascii_lowercase();
                let matched = if want.starts_with('.') {
                    low.ends_with(want)
                } else {
                    low == *want
                };
                if matched && dl.starts_with("https://") {
                    chosen_name = name.to_string();
                    chosen_url = dl.to_string();
                    break;
                }
            }
            if !chosen_url.is_empty() {
                break;
            }
        }
    }
    let mut notes = release
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if notes.chars().count() > 800 {
        let truncated: String = notes.chars().take(797).collect();
        notes = format!("{}...", truncated.trim_end());
    }
    let release_name = release
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!tag.is_empty()).then_some(tag))
        .map(str::to_string)
        .unwrap_or_else(|| format!("FastMojoApp v{latest_version}"));
    let download_url = if chosen_url.is_empty() {
        release_url.clone()
    } else {
        chosen_url
    };
    json!({
        "current_version": current_version,
        "latest_version": latest_version,
        "update_available": is_newer_version(latest_version, current_version),
        "platform": platform_name,
        "release_name": release_name,
        "release_url": release_url,
        "download_url": download_url,
        "asset_name": chosen_name,
        "release_notes": notes,
        "checked_ok": true,
    })
}

/// Checks GitHub Releases (`GET /api/system/check-update`) for a newer Android APK; fails quietly offline.
pub async fn check_update() -> Json<Value> {
    let platform_name = if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        std::env::consts::OS
    };
    let user_agent = if platform_name == "android" {
        format!("FastMojoApp-Android/{APP_VERSION}")
    } else {
        format!("FastMojoApp/{APP_VERSION}")
    };
    let fallback = json!({
        "current_version": APP_VERSION,
        "latest_version": APP_VERSION,
        "update_available": false,
        "platform": platform_name,
        "release_name": "",
        "release_url": GITHUB_LATEST_RELEASE_PAGE,
        "download_url": GITHUB_LATEST_RELEASE_PAGE,
        "asset_name": "",
        "release_notes": "",
        "checked_ok": false,
    });
    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(4))
        .build()
    else {
        return Json(fallback);
    };
    let Ok(mut resp) = client
        .get(GITHUB_LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", user_agent)
        .send()
        .await
    else {
        return Json(fallback);
    };
    if !resp.status().is_success() {
        return Json(fallback);
    }
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        if buf.len().saturating_add(chunk.len()) > UPDATE_CHECK_MAX_BYTES {
            return Json(fallback);
        }
        buf.extend_from_slice(&chunk);
    }
    match serde_json::from_slice::<Value>(&buf) {
        Ok(val) if val.is_object() => Json(build_update_payload(&val, APP_VERSION)),
        _ => Json(fallback),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadState {
    pub status: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
    pub file_path: String,
    pub asset_name: String,
    pub error: String,
}

impl Default for UpdateDownloadState {
    fn default() -> Self {
        Self {
            status: "idle".to_string(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: 0.0,
            file_path: String::new(),
            asset_name: String::new(),
            error: String::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct UpdateDownloadRequest {
    pub download_url: String,
    #[serde(default)]
    pub asset_name: String,
}

fn update_download_state() -> &'static Mutex<UpdateDownloadState> {
    static STATE: std::sync::OnceLock<Mutex<UpdateDownloadState>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| Mutex::new(UpdateDownloadState::default()))
}

fn is_allowed_update_url(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("https://github.com/Jayanth0721/FastMojoApp-FMA/")
        || u.starts_with("https://objects.githubusercontent.com/")
}

fn safe_update_filename(raw_name: &str, url: &str) -> String {
    let trimmed = raw_name.trim();
    let candidate = if !trimmed.is_empty() {
        Path::new(trimmed)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("FastMojoApp-Setup.exe")
    } else {
        url.split('?')
            .next()
            .and_then(|u| u.rsplit('/').next())
            .filter(|s| !s.is_empty())
            .unwrap_or("FastMojoApp-Setup.exe")
    };
    let cleaned: String = candidate
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "FastMojoApp-Setup.exe".to_string()
    } else {
        cleaned
    }
}

/// Starts an in-app HTTPS update download to the local Downloads/FastMojoApp-Updates folder.
pub async fn start_update_download(Json(req): Json<UpdateDownloadRequest>) -> Json<UpdateDownloadState> {
    let url = req.download_url.trim().to_string();
    if !is_allowed_update_url(&url) {
        return Json(UpdateDownloadState {
            status: "error".to_string(),
            error: "Only official FastMojoApp GitHub release URLs are permitted.".to_string(),
            ..Default::default()
        });
    }
    let asset_name = safe_update_filename(&req.asset_name, &url);
    {
        if let Ok(mut st) = update_download_state().lock() {
            if st.status == "downloading" {
                return Json(st.clone());
            }
            *st = UpdateDownloadState {
                status: "downloading".to_string(),
                asset_name: asset_name.clone(),
                ..Default::default()
            };
        }
    }

    tokio::spawn(async move {
        let base_dir = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .map(|h| h.join("Downloads").join("FastMojoApp-Updates"))
            .unwrap_or_else(|| std::env::temp_dir().join("FastMojoApp-Updates"));
        let dir = if fs::create_dir_all(&base_dir).is_ok() {
            base_dir
        } else {
            let fallback = std::env::temp_dir().join("FastMojoApp-Updates");
            let _ = fs::create_dir_all(&fallback);
            fallback
        };
        let dest = dir.join(&asset_name);
        let tmp = dir.join(format!(".{asset_name}.part"));

        let set_err = |msg: String| {
            let _ = fs::remove_file(&tmp);
            if let Ok(mut st) = update_download_state().lock() {
                st.status = "error".to_string();
                st.error = msg;
            }
        };

        let Ok(client) = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()
        else {
            set_err("Failed to initialize HTTP downloader".to_string());
            return;
        };

        let ua = format!("FastMojoApp/{APP_VERSION}");
        let Ok(mut resp) = client.get(&url).header("User-Agent", ua).send().await else {
            set_err("Network error downloading update".to_string());
            return;
        };
        if !resp.status().is_success() {
            set_err(format!("Download failed with HTTP {}", resp.status()));
            return;
        }
        let total = resp.content_length().unwrap_or(0);
        if let Ok(mut st) = update_download_state().lock() {
            st.total_bytes = total;
            st.file_path = dest.to_string_lossy().to_string();
        }
        let Ok(mut out) = fs::File::create(&tmp) else {
            set_err("Failed to create download file".to_string());
            return;
        };
        let mut downloaded: u64 = 0;
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    downloaded = downloaded.saturating_add(chunk.len() as u64);
                    if downloaded > MAX_UPDATE_DOWNLOAD_BYTES {
                        drop(out);
                        set_err("Update download exceeds size limit".to_string());
                        return;
                    }
                    if out.write_all(&chunk).is_err() {
                        set_err("Disk write error during download".to_string());
                        return;
                    }
                    let pct = if total > 0 {
                        ((downloaded as f64 / total as f64) * 1000.0).round() / 10.0
                    } else {
                        0.0
                    };
                    if let Ok(mut st) = update_download_state().lock() {
                        st.downloaded_bytes = downloaded;
                        st.percent = pct;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    set_err(format!("Stream interrupted: {e}"));
                    return;
                }
            }
        }
        let _ = out.flush();
        let _ = out.sync_all();
        drop(out);
        if total > 0 && downloaded != total {
            set_err(format!(
                "Incomplete download ({downloaded}/{total} bytes) — please retry."
            ));
            return;
        }
        if downloaded < 4096 {
            set_err(format!(
                "Downloaded file is too small ({downloaded} bytes) — please retry."
            ));
            return;
        }
        let lower_asset = asset_name.to_ascii_lowercase();
        let magic_ok = std::fs::File::open(&tmp)
            .ok()
            .and_then(|mut f| {
                use std::io::Read;
                let mut b = [0u8; 2];
                f.read_exact(&mut b).ok().map(|_| b)
            })
            .map(|b| {
                if lower_asset.ends_with(".exe") {
                    b == *b"MZ"
                } else if lower_asset.ends_with(".apk") {
                    b == *b"PK"
                } else {
                    true
                }
            })
            .unwrap_or(false);
        if !magic_ok {
            set_err("Downloaded update file is corrupted — please retry.".to_string());
            return;
        }
        if fs::rename(&tmp, &dest).is_err() {
            set_err("Failed finalizing update file".to_string());
            return;
        }
        if let Ok(mut st) = update_download_state().lock() {
            st.status = "done".to_string();
            st.downloaded_bytes = downloaded;
            st.total_bytes = total.max(downloaded);
            st.percent = 100.0;
            st.file_path = dest.to_string_lossy().to_string();
            st.error.clear();
        }
    });

    let snap = update_download_state()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    Json(snap)
}

pub async fn get_update_download_status() -> Json<UpdateDownloadState> {
    let snap = update_download_state()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    Json(snap)
}

pub async fn install_downloaded_update() -> Json<Value> {
    let snap = update_download_state()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let p = PathBuf::from(&snap.file_path);
    if snap.status != "done" || snap.file_path.is_empty() || !p.is_file() {
        return Json(json!({
            "success": false,
            "file_path": snap.file_path,
            "message": "No downloaded update ready yet."
        }));
    }
    #[cfg(target_os = "windows")]
    {
        let res = if snap.file_path.to_ascii_lowercase().ends_with(".exe") {
            std::process::Command::new(&p)
                .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
                .spawn()
        } else {
            std::process::Command::new("explorer")
                .arg(format!("/select,{}", p.display()))
                .spawn()
        };
        return match res {
            Ok(_) => Json(json!({
                "success": true,
                "file_path": snap.file_path,
                "message": format!("Installing {} — app will close and restart automatically.", snap.asset_name)
            })),
            Err(e) => Json(json!({
                "success": false,
                "file_path": snap.file_path,
                "message": e.to_string()
            })),
        };
    }
    #[cfg(not(target_os = "windows"))]
    {
        Json(json!({
            "success": false,
            "file_path": snap.file_path,
            "message": "Open downloaded APK/package from your device file manager."
        }))
    }
}

/// Returns `/health` and `/api/health` payload matching `frontend/src/api/types.rs`.
pub async fn health(State(state): State<AppState>) -> Result<Json<HealthResponse>, StatusCode> {
    let storage = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .to_storage_config();
    let lan_ip = state
        .inner
        .local_ip
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();
    Ok(Json(HealthResponse {
        status: "ok",
        version: APP_VERSION,
        lan_ip,
        features: ["media", "convert", "vault"],
        capabilities: HealthCapabilities {
            pdf_to_docx: true,
            docx_to_pdf: true,
            images: true,
            text_to_pdf: true,
            libreoffice: false,
            ms_word: false,
            ffmpeg: true,
            spreadsheets: true,
            ffprobe: true,
            pillow: true,
            pdf_editor: true,
            ocr: true,
        },
        storage,
    }))
}

/// Returns active storage paths (`GET /api/system/storage`).
pub async fn get_storage(State(state): State<AppState>) -> Result<Json<StorageConfig>, StatusCode> {
    let cfg = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .to_storage_config();
    Ok(Json(cfg))
}

/// Updates workspace directories (`POST /api/system/storage`), validating before mutating state.
pub async fn update_storage(
    State(state): State<AppState>,
    Json(req): Json<StorageUpdateRequest>,
) -> Result<Json<Value>, StatusCode> {
    for candidate in [&req.workspace_root, &req.uploads, &req.converted, &req.vault]
        .into_iter()
        .flatten()
    {
        if has_unsafe_path_component(candidate) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }

    let mut candidate_dirs = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();

    if let Some(root) = req.workspace_root.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        candidate_dirs.root = PathBuf::from(root);
        if req.uploads.as_ref().map(|s| s.trim().is_empty()).unwrap_or(true) {
            candidate_dirs.uploads = candidate_dirs.root.join("uploads");
        }
        if req.converted.as_ref().map(|s| s.trim().is_empty()).unwrap_or(true) {
            candidate_dirs.converted = candidate_dirs.root.join("converted");
        }
        if req.vault.as_ref().map(|s| s.trim().is_empty()).unwrap_or(true) {
            candidate_dirs.vault = candidate_dirs.root.join("vault");
        }
    }
    if let Some(uploads) = req.uploads.filter(|s| !s.trim().is_empty()) {
        candidate_dirs.uploads = PathBuf::from(uploads);
    }
    if let Some(converted) = req.converted.filter(|s| !s.trim().is_empty()) {
        candidate_dirs.converted = PathBuf::from(converted);
    }
    if let Some(vault) = req.vault.filter(|s| !s.trim().is_empty()) {
        candidate_dirs.vault = PathBuf::from(vault);
    }
    if let Some(done) = req.setup_completed {
        candidate_dirs.setup_completed = done;
    }
    if let Some(perms) = req.permissions {
        candidate_dirs.permissions = perms;
    }

    if req.create_missing {
        candidate_dirs.ensure_all().map_err(|_| StatusCode::BAD_REQUEST)?;
    } else {
        for p in [
            &candidate_dirs.uploads,
            &candidate_dirs.converted,
            &candidate_dirs.vault,
        ] {
            if !p.exists() || !p.is_dir() {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    }
    candidate_dirs
        .save_config()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let response_cfg = candidate_dirs.to_storage_config();
    let mut active_dirs = state
        .inner
        .dirs
        .write()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    *active_dirs = candidate_dirs;

    Ok(Json(json!({ "success": true, "storage": response_cfg })))
}

/// Native OS folder picker (`POST /api/system/pick-folder`).
pub async fn pick_folder() -> Json<Value> {
    #[cfg(target_os = "windows")]
    {
        let chosen = tokio::task::spawn_blocking(|| {
            rfd::FileDialog::new()
                .set_title("Select FastMojo Storage Folder")
                .pick_folder()
        })
        .await
        .ok()
        .flatten();
        return match chosen {
            Some(p) => Json(json!({
                "success": true,
                "path": p.to_string_lossy().to_string(),
                "cancelled": false
            })),
            None => Json(json!({
                "success": true,
                "path": "",
                "cancelled": true
            })),
        };
    }
    #[cfg(not(target_os = "windows"))]
    Json(json!({
        "success": false,
        "path": "",
        "cancelled": true,
        "error": "Use Android system file picker inside app shell."
    }))
}

/// Native OS media file picker (`POST /api/system/pick-file`) registering the picked file cleanly.
pub async fn pick_file(State(state): State<AppState>) -> Json<Value> {
    #[cfg(target_os = "windows")]
    {
        let chosen = tokio::task::spawn_blocking(|| {
            rfd::FileDialog::new()
                .set_title("Open Media File in FastMojoApp")
                .add_filter(
                    "Media Files",
                    &[
                        "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mp3", "wav",
                        "flac", "ogg", "m4a", "mp4a", "aac", "wma", "jpg", "jpeg", "png", "webp",
                    ],
                )
                .pick_file()
        })
        .await
        .ok()
        .flatten();
        let Some(p) = chosen else {
            return Json(json!({ "success": true, "cancelled": true, "item": Value::Null }));
        };
        let path_str = p.to_string_lossy().to_string();
        if let Some((item_id, name)) =
            crate::media::register_direct_local_file_in_state(&state, &path_str)
        {
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let modified = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64());
            let mime = crate::media::media_mime_type(&p);
            return Json(json!({
                "success": true,
                "cancelled": false,
                "item": {
                    "id": item_id,
                    "name": name,
                    "size": size,
                    "category": if mime.starts_with("audio/") { "audio" } else if mime.starts_with("image/") { "image" } else { "video" },
                    "mime": mime,
                    "modified": modified,
                    "url": format!("/api/media/local-stream/{item_id}"),
                }
            }));
        }
        return Json(json!({
            "success": false,
            "cancelled": false,
            "item": Value::Null,
            "error": "Unsupported media file"
        }));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = state;
        Json(json!({
            "success": false,
            "cancelled": true,
            "item": Value::Null,
            "error": "Unsupported on this OS"
        }))
    }
}

/// Multi-select native OS media picker (`POST /api/system/pick-files`).
pub async fn pick_files(State(state): State<AppState>) -> Json<Value> {
    #[cfg(target_os = "windows")]
    {
        let chosen = tokio::task::spawn_blocking(|| {
            rfd::FileDialog::new()
                .set_title("Add Media Files to Local Library (0 Upload)")
                .add_filter(
                    "Media Files",
                    &[
                        "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mp3", "wav",
                        "flac", "ogg", "m4a", "mp4a", "aac", "wma", "jpg", "jpeg", "png", "webp",
                    ],
                )
                .pick_files()
        })
        .await
        .ok()
        .flatten();
        let Some(paths) = chosen else {
            return Json(json!({ "success": true, "cancelled": true, "items": [] }));
        };
        let mut items = Vec::new();
        for p in paths {
            let path_str = p.to_string_lossy().to_string();
            if let Some((item_id, name)) =
                crate::media::register_direct_local_file_in_state(&state, &path_str)
            {
                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                let modified = std::fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64());
                let mime = crate::media::media_mime_type(&p);
                items.push(json!({
                    "id": item_id,
                    "name": name,
                    "size": size,
                    "category": if mime.starts_with("audio/") { "audio" } else if mime.starts_with("image/") { "image" } else { "video" },
                    "mime": mime,
                    "modified": modified,
                    "url": format!("/api/media/local-stream/{item_id}"),
                }));
            }
        }
        return Json(json!({
            "success": true,
            "cancelled": false,
            "items": items
        }));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = state;
        Json(json!({
            "success": false,
            "cancelled": true,
            "items": [],
            "error": "Unsupported on this OS"
        }))
    }
}

/// Reads persisted settings (`GET /api/settings`).
pub async fn get_settings(State(state): State<AppState>) -> Result<Json<AppSettings>, StatusCode> {
    let s = state
        .inner
        .settings
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();
    Ok(Json(s))
}

/// Patches persisted settings (`PATCH /api/settings`) and saves atomically to `<config_home>`.
pub async fn patch_settings(
    State(state): State<AppState>,
    Json(patch): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let config_home = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .config_home
        .clone();
    let updated = {
        let mut settings = state
            .inner
            .settings
            .write()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if let Some(obj) = patch.as_object() {
            if let Some(v) = obj.get("theme").and_then(|v| v.as_str()) {
                settings.theme = v.to_string();
            }
            if let Some(v) = obj.get("vault_autosave").and_then(|v| v.as_bool()) {
                settings.vault_autosave = v;
            }
            if let Some(v) = obj.get("default_export_fmt").and_then(|v| v.as_str()) {
                settings.default_export_fmt = v.to_string();
            }
            if let Some(v) = obj.get("ollama_url").and_then(|v| v.as_str()) {
                settings.ollama_url = v.to_string();
            }
            if let Some(v) = obj.get("ollama_model").and_then(|v| v.as_str()) {
                settings.ollama_model = v.to_string();
            }
            if let Some(v) = obj.get("media_language").and_then(|v| v.as_str()) {
                settings.media_language = v.to_string();
            }
            if let Some(v) = obj.get("app_rating").and_then(|v| v.as_u64()) {
                settings.app_rating = v.min(5) as u8;
            }
            if let Some(v) = obj.get("lan_full_access").and_then(|v| v.as_bool()) {
                settings.lan_full_access = v;
            }
        }
        save_settings(&config_home, &settings).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        settings.clone()
    };
    state.emit_event("settings.updated", json!({ "theme": updated.theme }));
    Ok(Json(json!({ "success": true, "settings": updated })))
}

/// Reads Projector Mode / Keep-Awake status (`GET /api/system/projector`).
pub async fn get_projector(State(state): State<AppState>) -> Json<Value> {
    let manual = state.inner.manual_projector_enabled.load(Ordering::SeqCst);
    let enabled = state.inner.projector_enabled.load(Ordering::SeqCst);
    Json(json!({
        "success": true,
        "enabled": enabled,
        "manual_enabled": manual,
        "windows_supported": false,
        "keep_awake_active": state.inner.keep_awake_active.load(Ordering::SeqCst),
    }))
}

/// Toggles Projector Keep-Awake (`POST /api/system/projector`), notifying Kotlin WakeLock hook.
pub async fn toggle_projector(
    State(state): State<AppState>,
    Json(req): Json<ProjectorToggleRequest>,
) -> Json<Value> {
    let needed = {
        let _guard = state
            .inner
            .projector_sync_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state
            .inner
            .manual_projector_enabled
            .store(req.enabled, Ordering::SeqCst);
        let needed = req.enabled || state.inner.parties.any_active_projector();
        state.set_projector_state_locked(needed, true);
        needed
    };
    Json(json!({
        "success": true,
        "enabled": needed,
        "windows_supported": false,
        "keep_awake_active": needed,
    }))
}

/// Server-Sent Events stream (`GET /api/events`) emitting desktop-parity `connected` / `update` frames.
pub async fn sse_events(
    State(state): State<AppState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let rx = state.inner.events_tx.subscribe();
    let hello = json!({
        "type": "connected",
        "ts": unix_iso_now(),
    })
    .to_string();
    let initial = tokio_stream::once(Ok(Event::default().event("connected").data(hello)));
    let updates = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(text) => Some(Ok(Event::default().event("update").data(text))),
        Err(_) => None,
    });
    Sse::new(initial.chain(updates)).keep_alive(KeepAlive::default())
}

const BACKUP_LARGE_FILE_LIMIT: u64 = 64 * 1024 * 1024;
static BACKUP_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TempCleanupStream<S> {
    pub(crate) inner: S,
    pub(crate) cleanup_path: Option<PathBuf>,
}

impl<S: tokio_stream::Stream<Item = io::Result<Bytes>> + Unpin> tokio_stream::Stream
    for TempCleanupStream<S>
{
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

impl<S> Drop for TempCleanupStream<S> {
    fn drop(&mut self) {
        if let Some(path) = self.cleanup_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn add_dir_to_zip<W: Write + io::Seek>(
    zw: &mut ZipWriter<W>,
    opts: SimpleFileOptions,
    prefix: &str,
    root: &Path,
    large_limit: Option<u64>,
    skipped_large: &mut Vec<Value>,
) {
    if !root.exists() {
        return;
    }
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tmp") {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let rel = if rel_dir.is_empty() {
                name
            } else {
                format!("{rel_dir}/{name}")
            };
            let path = entry.path();
            if ft.is_dir() {
                stack.push((path, rel));
            } else if ft.is_file() {
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if let Some(cap) = large_limit {
                    if meta.len() > cap {
                        skipped_large.push(json!({
                            "path": format!("{prefix}/{rel}"),
                            "size": meta.len(),
                        }));
                        continue;
                    }
                }
                let Ok(mut file) = fs::File::open(&path) else {
                    continue;
                };
                if zw.start_file(format!("{prefix}/{rel}"), opts).is_ok() {
                    let _ = io::copy(&mut file, zw);
                }
            }
        }
    }
}

pub(crate) fn config_temp_path(config_home: &Path, prefix: &str, seq: u64, ext: &str) -> PathBuf {
    config_home.join(format!(".{prefix}_{}_{}.{}", std::process::id(), seq, ext))
}

fn backup_temp_path(config_home: &Path, seq: u64) -> PathBuf {
    config_temp_path(config_home, "fastmojo_backup", seq, "zip.tmp")
}

/// Streams a full backup ZIP (`GET /api/backup/export`) containing vault notes, uploads, converted outputs,
/// and sanitized workspace config JSONs (`keep_notes.json`, `settings.json`, `workspace_config.json`).
pub async fn export_backup(State(state): State<AppState>) -> Response {
    let Ok(dirs) = state.inner.dirs.read().map(|d| d.clone()) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "detail": "State lock error" })))
            .into_response();
    };
    let seq = BACKUP_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_zip = backup_temp_path(&dirs.config_home, seq);
    let tmp_build = tmp_zip.clone();

    let build_res = tokio::task::spawn_blocking(move || -> io::Result<u64> {
        let out_file = fs::File::create(&tmp_build)?;
        let mut zw = ZipWriter::new(out_file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut skipped_large = Vec::new();

        add_dir_to_zip(&mut zw, opts, "vault", &dirs.vault, None, &mut skipped_large);
        add_dir_to_zip(
            &mut zw,
            opts,
            "uploads",
            &dirs.uploads,
            Some(BACKUP_LARGE_FILE_LIMIT),
            &mut skipped_large,
        );
        add_dir_to_zip(
            &mut zw,
            opts,
            "converted",
            &dirs.converted,
            Some(BACKUP_LARGE_FILE_LIMIT),
            &mut skipped_large,
        );

        for cfg_name in ["keep_notes.json", "settings.json", "workspace_config.json"] {
            let p = dirs.config_home.join(cfg_name);
            if p.is_file() {
                if let Ok(mut f) = fs::File::open(&p) {
                    if zw.start_file(cfg_name, opts).is_ok() {
                        let _ = io::copy(&mut f, &mut zw);
                    }
                }
            }
        }

        let manifest = serde_json::to_vec_pretty(&json!({
            "version": APP_VERSION,
            "created_at": crate::vault::utc_timestamp_display(),
            "skipped_large_files": skipped_large,
        }))
        .unwrap_or_else(|_| b"{}".to_vec());
        zw.start_file("backup_manifest.json", opts)?;
        zw.write_all(&manifest)?;

        let finished = zw.finish()?;
        Ok(finished.metadata()?.len())
    })
    .await;

    let size = match build_res {
        Ok(Ok(len)) => len,
        _ => {
            let _ = fs::remove_file(&tmp_zip);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "detail": "Failed to build backup archive" })),
            )
                .into_response();
        }
    };

    let Ok(file) = tokio::fs::File::open(&tmp_zip).await else {
        let _ = fs::remove_file(&tmp_zip);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Failed to open backup archive" })),
        )
            .into_response();
    };

    let stream = TempCleanupStream {
        inner: ReaderStream::with_capacity(file, 65_536),
        cleanup_path: Some(tmp_zip),
    };
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"fastmojo-backup.zip\"".to_string(),
            ),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_temp_path_lives_inside_config_home() {
        let cfg = PathBuf::from("android_app_files_dir");
        let p = backup_temp_path(&cfg, 7);
        assert!(p.starts_with(&cfg));
        assert!(!p.starts_with(std::env::temp_dir()));
        assert!(p.to_string_lossy().ends_with(".zip.tmp"));
    }

    #[test]
    fn update_checker_compares_versions_and_picks_android_apk() {
        assert!(is_newer_version("v3.2.4.0", "3.2.3.1"));
        assert!(is_newer_version("3.10.0", "3.2.4.0"));
        assert!(!is_newer_version("v3.2.4", "3.2.4.0"));
        assert!(!is_newer_version("3.2.3.1", "3.2.4.0"));

        let release = json!({
            "tag_name": "v3.3.0.0",
            "name": "FastMojoApp v3.3.0.0",
            "html_url": "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/tag/v3.3.0.0",
            "body": "Android APK + Windows update",
            "assets": [
                {
                    "name": "FastMojoApp-Setup.exe",
                    "browser_download_url": "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/download/v3.3.0.0/FastMojoApp-Setup.exe"
                },
                {
                    "name": "FastMojoApp-Android-arm64.apk",
                    "browser_download_url": "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/download/v3.3.0.0/FastMojoApp-Android-arm64.apk"
                }
            ]
        });
        let res = build_update_payload_for(&release, "3.2.4.0", "android");
        assert_eq!(res["checked_ok"], true);
        assert_eq!(res["update_available"], true);
        assert_eq!(res["platform"], "android");
        assert_eq!(res["asset_name"], "FastMojoApp-Android-arm64.apk");
        assert!(res["download_url"]
            .as_str()
            .unwrap()
            .ends_with("FastMojoApp-Android-arm64.apk"));
    }
}
