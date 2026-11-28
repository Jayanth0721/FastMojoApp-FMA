//! API types matching FastAPI backend responses.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFile {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub modified: Option<f64>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub codec: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaListResponse {
    pub video: Vec<MediaFile>,
    pub audio: Vec<MediaFile>,
    pub image: Vec<MediaFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadResponse {
    pub files: Vec<UploadedFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadedFile {
    pub filename: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SystemCapabilities {
    #[serde(default)]
    pub pdf_to_docx: bool,
    #[serde(default)]
    pub docx_to_pdf: bool,
    #[serde(default)]
    pub libreoffice: bool,
    #[serde(default)]
    pub ms_word: bool,
    #[serde(default)]
    pub ffprobe: bool,
    #[serde(default)]
    pub pillow: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StoragePaths {
    #[serde(default)]
    pub uploads: String,
    #[serde(default)]
    pub converted: String,
    #[serde(default)]
    pub vault: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    #[serde(default)]
    pub version: String,
    pub features: Vec<String>,
    #[serde(default)]
    pub capabilities: SystemCapabilities,
    #[serde(default)]
    pub storage: StoragePaths,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertResponse {
    pub success: bool,
    pub filename: Option<String>,
    pub direction: Option<String>,
    pub size: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertedFile {
    pub filename: String,
    pub size: u64,
    #[serde(default)]
    pub modified: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertListResponse {
    pub files: Vec<ConvertedFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultItem {
    #[serde(rename = "type")]
    pub item_type: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub children: Option<Vec<VaultItem>>,
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultReadResponse {
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultWriteResponse {
    pub success: bool,
    #[serde(default)]
    pub path: Option<String>,
}

// ==========================================
// Cloud & Home Server / NAS Types
// ==========================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudConfig {
    pub provider: String,
    pub name: String,
    pub config_type: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password_masked: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub last_synced: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudConfigsResponse {
    pub configs: Vec<CloudConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudTestResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub quota: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteFile {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    #[serde(rename = "type")]
    pub file_type: String,
    #[serde(default)]
    pub modified: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudBrowseResponse {
    pub current_path: String,
    pub files: Vec<RemoteFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudImportResponse {
    pub success: bool,
    pub filename: String,
    pub size: u64,
    #[serde(default)]
    pub message: Option<String>,
}
