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
    #[serde(default)]
    pub dpi: Option<u32>,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub path: Option<String>,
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
    #[serde(default)]
    pub ffmpeg: bool,
    #[serde(default)]
    pub pdf_editor: bool,
    #[serde(default)]
    pub ocr: bool,
}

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

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StoragePaths {
    #[serde(default)]
    pub workspace_root: String,
    #[serde(default)]
    pub uploads: String,
    #[serde(default)]
    pub converted: String,
    #[serde(default)]
    pub vault: String,
    #[serde(default)]
    pub setup_completed: bool,
    #[serde(default)]
    pub permissions: StoragePermissions,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageUpdateRequest {
    pub workspace_root: String,
    pub uploads: String,
    pub converted: String,
    pub vault: String,
    pub create_missing: bool,
    pub setup_completed: bool,
    pub permissions: StoragePermissions,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StorageUpdateResponse {
    pub success: bool,
    pub storage: StoragePaths,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PickFolderResponse {
    pub success: bool,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub error: Option<String>,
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


// ==========================================
// File & PDF Studio Types
// ==========================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfPageMeta {
    pub page: usize,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub rotation: i32,
    #[serde(default)]
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfInspectResponse {
    pub success: bool,
    #[serde(default)]
    pub page_count: usize,
    #[serde(default)]
    pub pages: Vec<PdfPageMeta>,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfPageCardPlan {
    pub source_page: usize,
    pub rotate: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfMarkupItem {
    pub kind: String,
    pub page: usize,
    pub x_pct: f64,
    pub y_pct: f64,
    pub w_pct: f64,
    pub h_pct: f64,
    pub text: String,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfOpResponse {
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub pages: Option<usize>,
    #[serde(default)]
    pub pages_stamped: Option<usize>,
    #[serde(default)]
    pub annotated_page: Option<usize>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub pages_processed: Option<usize>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeepNote {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_keep_color")]
    pub color: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub updated_at: String,
}

fn default_keep_color() -> String {
    "default".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeepSaveResponse {
    pub success: bool,
    #[serde(default)]
    pub notes: Vec<KeepNote>,
}
