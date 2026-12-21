//! Workspace directories, atomic settings persistence, and path traversal guards.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

/// Module permission toggles matching `StoragePermissions` in the Dioxus frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoragePermissions {
    #[serde(default = "default_true")]
    pub local_storage: bool,
    #[serde(default = "default_true")]
    pub media_library: bool,
    #[serde(default = "default_true")]
    pub pdf_studio: bool,
    #[serde(default = "default_true")]
    pub knowledge_vault: bool,
}

fn default_true() -> bool {
    true
}

impl Default for StoragePermissions {
    fn default() -> Self {
        Self {
            local_storage: true,
            media_library: true,
            pdf_studio: true,
            knowledge_vault: true,
        }
    }
}

/// Active directory paths and onboarding flags persisted to `<config_home>/workspace_config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorageConfig {
    pub workspace_root: String,
    pub uploads: String,
    pub converted: String,
    pub vault: String,
    pub setup_completed: bool,
    #[serde(default)]
    pub permissions: StoragePermissions,
}

/// Application preferences persisted to `<config_home>/settings.json`, matching desktop defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_true")]
    pub vault_autosave: bool,
    #[serde(default = "default_export_fmt")]
    pub default_export_fmt: String,
    #[serde(default = "default_ollama_url")]
    pub ollama_url: String,
    #[serde(default = "default_ollama_model")]
    pub ollama_model: String,
    #[serde(default)]
    pub media_language: String,
    #[serde(default)]
    pub app_rating: u8,
    #[serde(default)]
    pub lan_full_access: bool,
    #[serde(default)]
    pub local_media_roots: Vec<String>,
}

fn default_theme() -> String {
    "dark".to_string()
}

fn default_export_fmt() -> String {
    "html".to_string()
}

fn default_ollama_url() -> String {
    "http://127.0.0.1:11434".to_string()
}

fn default_ollama_model() -> String {
    "llama3.2".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            vault_autosave: true,
            default_export_fmt: default_export_fmt(),
            ollama_url: default_ollama_url(),
            ollama_model: default_ollama_model(),
            media_language: String::new(),
            app_rating: 0,
            lan_full_access: false,
            local_media_roots: Vec::new(),
        }
    }
}

/// Resolved workspace storage directories on disk.
#[derive(Debug, Clone)]
pub struct WorkspaceDirs {
    /// Immutable bootstrap home holding `workspace_config.json` and `settings.json`.
    pub config_home: PathBuf,
    pub root: PathBuf,
    pub uploads: PathBuf,
    pub converted: PathBuf,
    pub vault: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub setup_completed: bool,
    pub permissions: StoragePermissions,
}

impl WorkspaceDirs {
    /// Initializes workspace directories, reading persisted config from `config_home`.
    pub fn new(config_home: PathBuf, web_dir: Option<PathBuf>) -> std::io::Result<Self> {
        fs::create_dir_all(&config_home)?;
        let mut dirs = Self {
            uploads: config_home.join("uploads"),
            converted: config_home.join("converted"),
            vault: config_home.join("vault"),
            root: config_home.clone(),
            config_home,
            web_dir,
            setup_completed: false,
            permissions: StoragePermissions::default(),
        };
        let cfg_path = dirs.config_home.join("workspace_config.json");
        if cfg_path.exists() {
            if let Ok(raw) = fs::read_to_string(&cfg_path) {
                if let Ok(parsed) = serde_json::from_str::<StorageConfig>(&raw) {
                    if !parsed.workspace_root.is_empty() {
                        dirs.root = PathBuf::from(&parsed.workspace_root);
                    }
                    if !parsed.uploads.is_empty() {
                        dirs.uploads = PathBuf::from(&parsed.uploads);
                    }
                    if !parsed.converted.is_empty() {
                        dirs.converted = PathBuf::from(&parsed.converted);
                    }
                    if !parsed.vault.is_empty() {
                        dirs.vault = PathBuf::from(&parsed.vault);
                    }
                    dirs.setup_completed = parsed.setup_completed;
                    dirs.permissions = parsed.permissions;
                }
            }
        }
        dirs.ensure_all()?;
        Ok(dirs)
    }

    /// Creates workspace, upload, converted, and vault directories if missing.
    pub fn ensure_all(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.config_home)?;
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.uploads)?;
        fs::create_dir_all(&self.converted)?;
        fs::create_dir_all(&self.vault)?;
        Ok(())
    }

    /// Serializes current storage state into frontend contract shape.
    pub fn to_storage_config(&self) -> StorageConfig {
        StorageConfig {
            workspace_root: self.root.to_string_lossy().into_owned(),
            uploads: self.uploads.to_string_lossy().into_owned(),
            converted: self.converted.to_string_lossy().into_owned(),
            vault: self.vault.to_string_lossy().into_owned(),
            setup_completed: self.setup_completed,
            permissions: self.permissions.clone(),
        }
    }

    /// Atomically persists current storage config to `<config_home>/workspace_config.json`.
    pub fn save_config(&self) -> std::io::Result<()> {
        let body = serde_json::to_string_pretty(&self.to_storage_config())
            .map_err(std::io::Error::other)?;
        atomic_write(&self.config_home.join("workspace_config.json"), body.as_bytes())
    }
}

/// Writes `bytes` via a sibling temporary file + rename so partial writes cannot corrupt state.
pub fn atomic_write(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = target.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Checks if a string has parent traversal (`..`) or null bytes (allows benign filenames like `report..final.pdf`).
pub fn has_unsafe_path_component(raw: &str) -> bool {
    if raw.contains('\0') {
        return true;
    }
    let normalized = raw.replace('\\', "/");
    Path::new(&normalized)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

/// Loads `AppSettings` from `<config_home>/settings.json`, returning desktop defaults if missing.
pub fn load_settings(config_home: &Path) -> AppSettings {
    let path = config_home.join("settings.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
        .unwrap_or_default()
}

/// Atomically persists `AppSettings` to `<config_home>/settings.json`.
pub fn save_settings(config_home: &Path, settings: &AppSettings) -> std::io::Result<()> {
    let body = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    atomic_write(&config_home.join("settings.json"), body.as_bytes())
}

/// Resolves `rel` strictly inside `base`, blocking traversal, symlinks outside `base`, and null bytes.
pub fn safe_resolve(base: &Path, rel: &str) -> Result<PathBuf, StatusCode> {
    if rel.contains('\0') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let trimmed = rel.trim().replace('\\', "/");
    let cleaned = trimmed.trim_start_matches('/');
    if cleaned.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut out = PathBuf::new();
    for comp in Path::new(cleaned).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }

    let base_canon = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let candidate = base_canon.join(&out);
    if candidate.exists() {
        let cand_canon = fs::canonicalize(&candidate).map_err(|_| StatusCode::BAD_REQUEST)?;
        if !cand_canon.starts_with(&base_canon) || cand_canon == base_canon {
            return Err(StatusCode::BAD_REQUEST);
        }
        return Ok(cand_canon);
    }
    if let Some(parent) = candidate.parent() {
        if parent.exists() {
            let parent_canon = fs::canonicalize(parent).map_err(|_| StatusCode::BAD_REQUEST)?;
            if !parent_canon.starts_with(&base_canon) {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    }
    Ok(candidate)
}

/// Checks single filename segments (rejects separators, parent components `..`, or null bytes).
pub fn safe_filename(name: &str) -> Result<String, StatusCode> {
    if name.contains('\0') || name.contains('/') || name.contains('\\') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(trimmed.to_string())
}
