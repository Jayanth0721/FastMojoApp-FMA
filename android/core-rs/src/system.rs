//! Shared runtime state and system/health/storage/settings/projector handlers.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::config::{
    load_settings, save_settings, AppSettings, StorageConfig, StoragePermissions, WorkspaceDirs,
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
    pub keep_awake_active: AtomicBool,
    pub lan_lock_enabled: AtomicBool,
    pub events_tx: broadcast::Sender<String>,
    pub keep_awake_hook: KeepAwakeHook,
    pub local_ip: RwLock<String>,
}

impl AppState {
    /// Constructs a new `AppState` rooted at `root` with optional JNI keep-awake callback.
    pub fn new(
        root: PathBuf,
        web_dir: Option<PathBuf>,
        keep_awake_hook: Option<KeepAwakeHook>,
    ) -> std::io::Result<Self> {
        let dirs = WorkspaceDirs::new(root.clone(), web_dir)?;
        let settings = load_settings(&root);
        let (events_tx, _) = broadcast::channel(128);
        let hook = keep_awake_hook.unwrap_or_else(|| Arc::new(|_| {}));
        Ok(Self {
            inner: Arc::new(AppStateInner {
                dirs: RwLock::new(dirs),
                settings: RwLock::new(settings),
                projector_enabled: AtomicBool::new(false),
                keep_awake_active: AtomicBool::new(false),
                lan_lock_enabled: AtomicBool::new(true),
                events_tx,
                keep_awake_hook: hook,
                local_ip: RwLock::new("127.0.0.1".to_string()),
            }),
        })
    }

    /// Emits a JSON event on the `/api/events` SSE channel.
    pub fn emit_event(&self, kind: &str, payload: Value) {
        let msg = json!({ "event": kind, "data": payload }).to_string();
        let _ = self.inner.events_tx.send(msg);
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

/// Returns `/health` and `/api/health` payload matching `frontend/src/api/types.rs`.
pub async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let storage = state
        .inner
        .dirs
        .read()
        .expect("dirs lock poisoned")
        .to_storage_config();
    let lan_ip = state.inner.local_ip.read().expect("ip lock").clone();
    Json(HealthResponse {
        status: "ok",
        version: "3.2.3.1",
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
    })
}

/// Returns active storage paths (`GET /api/system/storage`).
pub async fn get_storage(State(state): State<AppState>) -> Json<StorageConfig> {
    let cfg = state
        .inner
        .dirs
        .read()
        .expect("dirs lock")
        .to_storage_config();
    Json(cfg)
}

/// Updates workspace directories (`POST /api/system/storage`), rejecting unsafe relative traversal.
pub async fn update_storage(
    State(state): State<AppState>,
    Json(req): Json<StorageUpdateRequest>,
) -> Result<Json<Value>, StatusCode> {
    let mut dirs = state.inner.dirs.write().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    for candidate in [&req.workspace_root, &req.uploads, &req.converted, &req.vault]
        .into_iter()
        .flatten()
    {
        if candidate.contains("..") {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    if let Some(root) = req.workspace_root.filter(|s| !s.trim().is_empty()) {
        dirs.root = PathBuf::from(root);
    }
    if let Some(uploads) = req.uploads.filter(|s| !s.trim().is_empty()) {
        dirs.uploads = PathBuf::from(uploads);
    }
    if let Some(converted) = req.converted.filter(|s| !s.trim().is_empty()) {
        dirs.converted = PathBuf::from(converted);
    }
    if let Some(vault) = req.vault.filter(|s| !s.trim().is_empty()) {
        dirs.vault = PathBuf::from(vault);
    }
    if let Some(done) = req.setup_completed {
        dirs.setup_completed = done;
    }
    if let Some(perms) = req.permissions {
        dirs.permissions = perms;
    }
    if req.create_missing {
        dirs.ensure_all().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    let _ = dirs.save_config();
    Ok(Json(json!({ "success": true, "storage": dirs.to_storage_config() })))
}

/// Android folder picker fallback response (`POST /api/system/pick-folder`).
pub async fn pick_folder() -> Json<Value> {
    Json(json!({
        "success": false,
        "path": "",
        "cancelled": true,
        "error": "Use Android system file picker inside app shell."
    }))
}

/// Reads persisted settings (`GET /api/settings`).
pub async fn get_settings(State(state): State<AppState>) -> Json<AppSettings> {
    let s = state.inner.settings.read().expect("settings lock").clone();
    Json(s)
}

/// Patches persisted settings (`PATCH /api/settings`) and saves atomically.
pub async fn patch_settings(
    State(state): State<AppState>,
    Json(patch): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let root = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .root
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
        save_settings(&root, &settings).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        settings.clone()
    };
    state.emit_event("settings_updated", json!({ "theme": updated.theme }));
    Ok(Json(json!({ "success": true, "settings": updated })))
}

/// Reads Projector Mode / Keep-Awake status (`GET /api/system/projector`).
pub async fn get_projector(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "success": true,
        "enabled": state.inner.projector_enabled.load(Ordering::SeqCst),
        "windows_supported": false,
        "keep_awake_active": state.inner.keep_awake_active.load(Ordering::SeqCst),
    }))
}

/// Toggles Projector Keep-Awake (`POST /api/system/projector`), notifying Kotlin WakeLock hook.
pub async fn toggle_projector(
    State(state): State<AppState>,
    Json(req): Json<ProjectorToggleRequest>,
) -> Json<Value> {
    state.inner.projector_enabled.store(req.enabled, Ordering::SeqCst);
    state.inner.keep_awake_active.store(req.enabled, Ordering::SeqCst);
    (state.inner.keep_awake_hook)(req.enabled);
    state.emit_event("projector", json!({ "enabled": req.enabled }));
    Json(json!({
        "success": true,
        "enabled": req.enabled,
        "windows_supported": false,
        "keep_awake_active": req.enabled,
    }))
}

/// Server-Sent Events stream (`GET /api/events`).
pub async fn sse_events(
    State(state): State<AppState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let rx = state.inner.events_tx.subscribe();
    let initial = tokio_stream::once(Ok(Event::default().data("{\"event\":\"connected\"}")));
    let updates = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(text) => Some(Ok(Event::default().data(text))),
        Err(_) => None,
    });
    Sse::new(initial.chain(updates)).keep_alive(KeepAlive::default())
}
