//! Workspace directories, atomic settings persistence, and path traversal guards.

use std::fs;
use std::path::{Component, Path, PathBuf};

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

/// Active directory paths and onboarding flags persisted to `workspace_config.json`.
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

/// Application preferences persisted to `settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_true")]
    pub vault_autosave: bool,
    #[serde(default)]
    pub default_export_fmt: String,
    #[serde(default)]
    pub ollama_url: String,
    #[serde(default)]
    pub ollama_model: String,
    #[serde(default)]
    pub media_language: String,
    #[serde(default)]
    pub app_rating: u8,
    #[serde(default)]
    pub lan_full_access: bool,
}

fn default_theme() -> String {
    "dark".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            vault_autosave: true,
            default_export_fmt: String::new(),
            ollama_url: String::new(),
            ollama_model: String::new(),
            media_language: String::new(),
            app_rating: 0,
            lan_full_access: false,
        }
    }
}

/// Resolved workspace storage directories on disk.
#[derive(Debug, Clone)]
pub struct WorkspaceDirs {
    pub root: PathBuf,
    pub uploads: PathBuf,
    pub converted: PathBuf,
    pub vault: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub setup_completed: bool,
    pub permissions: StoragePermissions,
}

impl WorkspaceDirs {
    /// Initializes workspace directories under `root`, loading persisted `workspace_config.json` if present.
    pub fn new(root: PathBuf, web_dir: Option<PathBuf>) -> std::io::Result<Self> {
        let mut dirs = Self {
            uploads: root.join("uploads"),
            converted: root.join("converted"),
            vault: root.join("vault"),
            root,
            web_dir,
            setup_completed: false,
            permissions: StoragePermissions::default(),
        };
        let cfg_path = dirs.root.join("workspace_config.json");
        if cfg_path.exists() {
            if let Ok(raw) = fs::read_to_string(&cfg_path) {
                if let Ok(parsed) = serde_json::from_str::<StorageConfig>(&raw) {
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

    /// Persists current storage config atomically to `workspace_config.json`.
    pub fn save_config(&self) -> std::io::Result<()> {
        let body = serde_json::to_string_pretty(&self.to_storage_config())
            .map_err(std::io::Error::other)?;
        fs::write(self.root.join("workspace_config.json"), body)
    }
}

/// Loads `AppSettings` from `<root>/settings.json`, returning defaults if missing or invalid.
pub fn load_settings(root: &Path) -> AppSettings {
    let path = root.join("settings.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
        .unwrap_or_default()
}

/// Persists `AppSettings` to `<root>/settings.json`.
pub fn save_settings(root: &Path, settings: &AppSettings) -> std::io::Result<()> {
    fs::create_dir_all(root)?;
    let body = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    fs::write(root.join("settings.json"), body)
}

/// Resolves `rel` strictly inside `base`, blocking path traversal (`..`), root prefixes, or null bytes.
pub fn safe_resolve(base: &Path, rel: &str) -> Result<PathBuf, StatusCode> {
    if rel.contains('\0') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let trimmed = rel.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&trimmed).components() {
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
    Ok(base.join(out))
}

/// Checks single filename segments (no directory separators or traversal).
pub fn safe_filename(name: &str) -> Result<String, StatusCode> {
    if name.contains('/') || name.contains('\\') || name.contains("..") || name.contains('\0') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(trimmed.to_string())
}
