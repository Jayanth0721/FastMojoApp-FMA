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

#[allow(dead_code)]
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

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct PickFileResponse {
    pub success: bool,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub item: Option<LocalFolderItem>,
    #[serde(default)]
    pub error: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct PickFilesResponse {
    pub success: bool,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub items: Vec<LocalFolderItem>,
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
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub offline: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudImportResponse {
    pub success: bool,
    pub filename: String,
    pub size: u64,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub offline: Option<bool>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudTransferResult {
    pub success: bool,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub remote_path: String,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub offline: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudTransferResponse {
    pub success: bool,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub direction: String,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub succeeded: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub results: Vec<CloudTransferResult>,
}

// ==========================================
// File & PDF Studio Types
// ==========================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfPageMeta {
    pub page: usize,
    #[serde(default)]
    pub label: String,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub rotation: i32,
    #[serde(default)]
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfTocEntry {
    pub level: i32,
    pub title: String,
    pub page: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfFontInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub font_type: String,
    #[serde(default)]
    pub embedded: bool,
    #[serde(default)]
    pub subset: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfAttachmentInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfAttachmentExtractResponse {
    pub success: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: usize,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub data_b64: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfXfdfExportResponse {
    pub success: bool,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub xfdf: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfXfdfImportResponse {
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub imported: usize,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfPermissionsInfo {
    #[serde(default)]
    pub print: bool,
    #[serde(default)]
    pub modify: bool,
    #[serde(default)]
    pub copy: bool,
    #[serde(default)]
    pub annotate: bool,
    #[serde(default)]
    pub fill_forms: bool,
    #[serde(default)]
    pub accessibility: bool,
    #[serde(default)]
    pub assemble: bool,
    #[serde(default)]
    pub print_hq: bool,
    #[serde(default)]
    pub needs_password: bool,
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
    pub toc: Vec<PdfTocEntry>,
    #[serde(default)]
    pub pdf_version: String,
    #[serde(default)]
    pub creator: String,
    #[serde(default)]
    pub producer: String,
    #[serde(default)]
    pub keywords: String,
    #[serde(default)]
    pub tagged: bool,
    #[serde(default)]
    pub fonts: Vec<PdfFontInfo>,
    #[serde(default)]
    pub font_count: usize,
    #[serde(default)]
    pub embedded_font_count: usize,
    #[serde(default)]
    pub form_field_count: usize,
    #[serde(default)]
    pub layers: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<PdfAttachmentInfo>,
    #[serde(default)]
    pub permissions: Option<PdfPermissionsInfo>,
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
pub struct PdfRenderPageResponse {
    pub success: bool,
    #[serde(default)]
    pub page: usize,
    #[serde(default)]
    pub page_count: usize,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfThumbItem {
    pub page: usize,
    pub image: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfThumbnailsResponse {
    pub success: bool,
    #[serde(default)]
    pub page_count: usize,
    #[serde(default)]
    pub thumbnails: Vec<PdfThumbItem>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfSearchMatch {
    pub page: usize,
    pub x_pct: f64,
    pub y_pct: f64,
    pub w_pct: f64,
    pub h_pct: f64,
    #[serde(default)]
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfSearchResponse {
    pub success: bool,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub matches: Vec<PdfSearchMatch>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCompressResponse {
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub pages: Option<usize>,
    #[serde(default)]
    pub original_bytes: Option<u64>,
    #[serde(default)]
    pub compressed_bytes: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfComparePageDiff {
    pub page: usize,
    pub identical: bool,
    #[serde(default)]
    pub added: usize,
    #[serde(default)]
    pub removed: usize,
    #[serde(default)]
    pub diff_lines: Vec<String>,
    #[serde(default)]
    pub left_image: String,
    #[serde(default)]
    pub right_image: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCompareResponse {
    pub success: bool,
    #[serde(default)]
    pub left_name: String,
    #[serde(default)]
    pub right_name: String,
    #[serde(default)]
    pub left_pages: usize,
    #[serde(default)]
    pub right_pages: usize,
    #[serde(default)]
    pub changed_pages: usize,
    #[serde(default)]
    pub identical_pages: usize,
    #[serde(default)]
    pub pages: Vec<PdfComparePageDiff>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfFormWidget {
    pub name: String,
    pub field_type: String,
    #[serde(default)]
    pub value: String,
    pub page: usize,
    pub x_pct: f64,
    pub y_pct: f64,
    pub w_pct: f64,
    pub h_pct: f64,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfFormsInspectResponse {
    pub success: bool,
    #[serde(default)]
    pub page_count: usize,
    #[serde(default)]
    pub fields: Vec<PdfFormWidget>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfNewFormField {
    pub name: String,
    pub kind: String,
    pub page: usize,
    pub x_pct: f64,
    pub y_pct: f64,
    pub w_pct: f64,
    pub h_pct: f64,
    pub value: String,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertJobSubmitResponse {
    pub success: bool,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertJobStatusResponse {
    pub success: bool,
    #[serde(default)]
    pub job_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub progress: u8,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaTrimResponse {
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfSignatureInfo {
    pub field: String,
    #[serde(default)]
    pub signer: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub signed_at: String,
    #[serde(default)]
    pub intact: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCertSignResponse {
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub signer: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub signed_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCertInspectResponse {
    pub success: bool,
    #[serde(default)]
    pub signatures: Vec<PdfSignatureInfo>,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PdfStandardsAudit {
    #[serde(default)]
    pub encryption_free: bool,
    #[serde(default)]
    pub js_free: bool,
    #[serde(default)]
    pub js_count: usize,
    #[serde(default)]
    pub attachments_free: bool,
    #[serde(default)]
    pub embedded_files: usize,
    #[serde(default)]
    pub has_title: bool,
    #[serde(default)]
    pub has_xmp: bool,
    #[serde(default)]
    pub fonts_detected: usize,
    #[serde(default)]
    pub compliant: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfStandardsResponse {
    pub success: bool,
    #[serde(default)]
    pub fixed: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub before: PdfStandardsAudit,
    #[serde(default)]
    pub after: PdfStandardsAudit,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfGuidedPipelineResponse {
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub steps_applied: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultSearchHit {
    pub path: String,
    pub name: String,
    pub snippet: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultSearchResponse {
    #[serde(default)]
    pub results: Vec<VaultSearchHit>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultSnapshotItem {
    pub id: String,
    pub created_at: String,
    pub size: u64,
    pub preview: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultSnapshotsResponse {
    #[serde(default)]
    pub snapshots: Vec<VaultSnapshotItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultSnapshotRestoreResponse {
    pub success: bool,
    pub path: String,
    pub content: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NormalStreamEnableResponse {
    pub success: bool,
    pub filename: String,
    pub lan_ip: String,
    pub watch_url: String,
    pub stream_url: String,
    pub qr_svg: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WatchStreamInfo {
    pub filename: String,
    pub stream_url: String,
    pub watch_url: String,
    pub lan_ip: String,
    #[serde(default)]
    pub auth_required: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartySyncState {
    pub party_id: String,
    pub filename: String,
    #[serde(default)]
    pub auth_mode: String,
    pub is_playing: bool,
    pub position_sec: f64,
    #[serde(default)]
    pub playback_rate: f64,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub audio_track: usize,
    #[serde(default)]
    pub projector_mode: bool,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub expires_in_sec: i64,
    #[serde(default)]
    pub viewer_count: usize,
    #[serde(default)]
    pub server_ts: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartyCreateResponse {
    pub success: bool,
    pub party_id: String,
    pub filename: String,
    pub auth_mode: String,
    pub otp: String,
    pub qr_token: String,
    pub host_secret: String,
    pub join_url: String,
    pub qr_url: String,
    pub otp_url: String,
    pub qr_svg: String,
    pub expires_at: f64,
    pub expires_in_sec: i64,
    pub lan_ip: String,
    pub projector_mode: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartyPublicInfo {
    pub party_id: String,
    pub filename: String,
    pub auth_mode: String,
    pub stopped: bool,
    pub join_open: bool,
    pub expires_in_sec: i64,
    pub authorized: bool,
    pub stream_url: String,
    #[serde(default)]
    pub sync: Option<PartySyncState>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartyJoinResponse {
    pub success: bool,
    pub viewer_token: String,
    pub party_id: String,
    pub filename: String,
    pub stream_url: String,
    pub sync: PartySyncState,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectorStateResponse {
    #[serde(default)]
    pub success: bool,
    pub enabled: bool,
    #[serde(default)]
    pub windows_supported: bool,
    #[serde(default)]
    pub keep_awake_active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaAudioTrack {
    pub audio_index: usize,
    pub stream_index: usize,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub channels: usize,
    #[serde(default)]
    pub bit_rate: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaSubtitleTrack {
    pub sub_index: usize,
    pub stream_index: usize,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub codec: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaTracksResponse {
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub tracks: Vec<MediaAudioTrack>,
    #[serde(default)]
    pub subtitles: Vec<MediaSubtitleTrack>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppSettingsPatchResponse {
    pub success: bool,
    pub settings: AppSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultTagItem {
    pub tag: String,
    pub count: usize,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultTagsResponse {
    #[serde(default)]
    pub tags: Vec<VaultTagItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultDailyResponse {
    pub path: String,
    pub content: String,
    pub created: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultTemplateItem {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultTemplatesResponse {
    #[serde(default)]
    pub templates: Vec<VaultTemplateItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultTemplateApplyResponse {
    pub success: bool,
    pub path: String,
    pub content: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultImportResponse {
    pub success: bool,
    #[serde(default)]
    pub imported: Vec<String>,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultAiResponse {
    pub available: bool,
    #[serde(default)]
    pub model: String,
    pub answer: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateCheckResponse {
    #[serde(default)]
    pub current_version: String,
    #[serde(default)]
    pub latest_version: String,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub release_name: String,
    #[serde(default)]
    pub release_url: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub asset_name: String,
    #[serde(default)]
    pub release_notes: String,
    #[serde(default)]
    pub checked_ok: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateDownloadStatus {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub downloaded_bytes: u64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub percent: f64,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub asset_name: String,
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateInstallResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalMediaFolder {
    pub id: String,
    pub name: String,
    pub count: usize,
    #[serde(default)]
    pub total_size: u64,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalMediaFoldersResponse {
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub permission_required: bool,
    #[serde(default)]
    pub all_files_required: bool,
    #[serde(default)]
    pub folders: Vec<LocalMediaFolder>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalFolderItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub modified: Option<f64>,
    #[serde(default)]
    pub path: Option<String>,
    pub url: String,
    #[serde(default)]
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalFolderItemsResponse {
    #[serde(default)]
    pub folder_id: String,
    #[serde(default)]
    pub folder_name: String,
    #[serde(default)]
    pub favorite_supported: bool,
    #[serde(default)]
    pub items: Vec<LocalFolderItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SystemTrashItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub modified: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SystemTrashResponse {
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub items: Vec<SystemTrashItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LocalMediaActionResult {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub confirmation_required: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferFileEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferCreateResponse {
    pub session_id: String,
    pub pin: String,
    pub session_token: String,
    #[serde(default)]
    pub lan_ip: String,
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub expires_in_sec: i64,
    pub join_url: String,
    #[serde(default)]
    pub qr_svg: String,
    #[serde(default)]
    pub files: Vec<TransferFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferInfoResponse {
    pub session_id: String,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub expired: bool,
    #[serde(default)]
    pub expires_in_sec: i64,
    #[serde(default)]
    pub file_count: usize,
    #[serde(default)]
    pub authorized: bool,
    #[serde(default)]
    pub files: Vec<TransferFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferJoinResponse {
    #[serde(default)]
    pub authorized: bool,
    pub session_id: String,
    pub session_token: String,
    #[serde(default)]
    pub expires_in_sec: i64,
    #[serde(default)]
    pub files: Vec<TransferFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferFilesResponse {
    pub session_id: String,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub expires_in_sec: i64,
    #[serde(default)]
    pub files: Vec<TransferFileEntry>,
}

// ---------------------------------------------------------------------------
// File Manager (Phase A) filesystem explorer types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsRoot {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsRootsResponse {
    #[serde(default)]
    pub roots: Vec<FsRoot>,
    #[serde(default)]
    pub home: String,
    #[serde(default)]
    pub default_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsCategoryCount {
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsCategoryCountsResponse {
    #[serde(default)]
    pub image: FsCategoryCount,
    #[serde(default)]
    pub video: FsCategoryCount,
    #[serde(default)]
    pub audio: FsCategoryCount,
    #[serde(default)]
    pub document: FsCategoryCount,
    #[serde(default)]
    pub scanned_files: usize,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub is_symlink: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub child_count: u64,
    #[serde(default)]
    pub modified_ms: u64,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub readonly: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsListResponse {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<FsEntry>,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub order: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsStatResponse {
    #[serde(flatten)]
    pub entry: FsEntry,
    #[serde(default)]
    pub child_count: u64,
    #[serde(default)]
    pub recursive_size: bool,
    #[serde(default)]
    pub accessed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsTrashItem {
    #[serde(default)]
    pub stored: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub original_path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub modified_ms: u64,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsTrashResponse {
    #[serde(default)]
    pub items: Vec<FsTrashItem>,
    #[serde(default)]
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsJournalInfo {
    #[serde(default)]
    pub can_undo: bool,
    #[serde(default)]
    pub can_redo: bool,
    #[serde(default)]
    pub undo_count: usize,
    #[serde(default)]
    pub redo_count: usize,
    #[serde(default)]
    pub undo_label: Option<String>,
    #[serde(default)]
    pub redo_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsOpResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub trashed: Option<bool>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(flatten)]
    pub journal: FsJournalInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsTextResponse {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub mime: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OfficeTextRun {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub font_family: String,
    #[serde(default)]
    pub font_size: f64,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OfficePreviewBlock {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub runs: Vec<OfficeTextRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OfficeSlideElement {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub fill: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub font_size: f64,
    #[serde(default)]
    pub font_family: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub align: String,
    #[serde(default)]
    pub src: String,
    #[serde(default)]
    pub shape: String,
    #[serde(default)]
    pub no_wrap: bool,
    #[serde(default)]
    pub line_spacing: f64,
    #[serde(default)]
    pub runs: Vec<OfficeTextRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OfficePreviewSection {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub blocks: Vec<OfficePreviewBlock>,
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub links: Vec<String>,
    #[serde(default)]
    pub bg_color: String,
    #[serde(default)]
    pub elements: Vec<OfficeSlideElement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OfficePreviewResponse {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub sections: Vec<OfficePreviewSection>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub slide_w: f64,
    #[serde(default)]
    pub slide_h: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsOpenLocalMediaResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub item: Option<LocalFolderItem>,
}

// ---------------------------------------------------------------------------
// File Manager (Phase B) job queue, batch rename & shelf types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsJobConflict {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub dest: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsJob {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub dest: Option<String>,
    #[serde(default)]
    pub trash: bool,
    #[serde(default)]
    pub conflict_policy: String,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub done_bytes: u64,
    #[serde(default)]
    pub total_items: usize,
    #[serde(default)]
    pub done_items: usize,
    #[serde(default)]
    pub skipped: usize,
    #[serde(default)]
    pub percent: f64,
    #[serde(default)]
    pub speed_bps: f64,
    #[serde(default)]
    pub eta_sec: u64,
    #[serde(default)]
    pub current_items: Vec<String>,
    #[serde(default)]
    pub pending_conflict: Option<FsJobConflict>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub started_at: Option<f64>,
    #[serde(default)]
    pub finished_at: Option<f64>,
    #[serde(default)]
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsJobsResponse {
    #[serde(default)]
    pub jobs: Vec<FsJob>,
    #[serde(default)]
    pub active_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsBatchRenameRequest {
    pub paths: Vec<String>,
    pub pattern: String,
    pub find: String,
    pub replace: String,
    pub use_regex: bool,
    pub case: String,
    pub start: i64,
    pub step: i64,
    pub dry_run: bool,
    pub date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsBatchRenameItem {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub parent: String,
    #[serde(default)]
    pub old_name: String,
    #[serde(default)]
    pub new_name: String,
    #[serde(default)]
    pub new_path: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsBatchRenameResponse {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub pattern: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub items: Vec<FsBatchRenameItem>,
    #[serde(default)]
    pub changed_count: usize,
    #[serde(default)]
    pub error_count: usize,
    #[serde(default)]
    pub can_apply: bool,
    #[serde(default)]
    pub success: Option<bool>,
    #[serde(default)]
    pub renamed: Option<usize>,
    #[serde(flatten)]
    pub journal: FsJournalInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsShelfItem {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub exists: bool,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsShelfResponse {
    #[serde(default)]
    pub items: Vec<FsShelfItem>,
    #[serde(default)]
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsZipResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub archive: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub entries: usize,
    #[serde(default)]
    pub size: u64,
    #[serde(flatten)]
    pub journal: FsJournalInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsShelfConvertItem {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsShelfConvertResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub converted: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub results: Vec<FsShelfConvertItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsShelfTransferResponse {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub pin: String,
    #[serde(default)]
    pub session_token: String,
    #[serde(default)]
    pub lan_ip: String,
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub expires_in_sec: i64,
    #[serde(default)]
    pub join_url: String,
    #[serde(default)]
    pub qr_svg: String,
    #[serde(default)]
    pub files: Vec<TransferFileEntry>,
    #[serde(default)]
    pub staged: Vec<String>,
}

// ---------------------------------------------------------------------------
// File Manager (Phase C) search, index status, archive extraction & NAS types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsSearchResponse {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub entries: Vec<FsEntry>,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub indexing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsIndexStatus {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub content_search: bool,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub building: bool,
    #[serde(default)]
    pub progress: usize,
    #[serde(default)]
    pub entry_count: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub last_built_ms: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub db_bytes: u64,
    #[serde(default)]
    pub db_ready: bool,
    #[serde(default)]
    pub indexed_roots: Vec<String>,
    #[serde(default)]
    pub index_dir: String,
    #[serde(default)]
    pub success: Option<bool>,
    #[serde(default)]
    pub started: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FsArchiveExtractResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub skipped: usize,
    #[serde(default)]
    pub dest: String,
    #[serde(default)]
    pub archive: String,
}

// ---------------------------------------------------------------------------
// Cleaner (Space Analyzer) types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerJunkCategory {
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerJunkSummary {
    #[serde(default)]
    pub apk: CleanerJunkCategory,
    #[serde(default)]
    pub installers: CleanerJunkCategory,
    #[serde(default)]
    pub archives: CleanerJunkCategory,
    #[serde(default)]
    pub temp: CleanerJunkCategory,
    #[serde(default)]
    pub screen_recordings: CleanerJunkCategory,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerFolderSize {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub file_count: usize,
    #[serde(default)]
    pub dir_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerFileEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub modified_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerJunkFile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub modified_ms: u64,
    #[serde(default)]
    pub category: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerScanResponse {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub file_count: usize,
    #[serde(default)]
    pub dir_count: usize,
    #[serde(default)]
    pub scanned_entries: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub scan_ms: u64,
    #[serde(default)]
    pub top_folders: Vec<CleanerFolderSize>,
    #[serde(default)]
    pub top_files: Vec<CleanerFileEntry>,
    #[serde(default)]
    pub junk: CleanerJunkSummary,
    #[serde(default)]
    pub junk_files: Vec<CleanerJunkFile>,
    #[serde(default)]
    pub empty_folders: Vec<String>,
    #[serde(default)]
    pub empty_folders_total: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerDuplicateItem {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub modified_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerDuplicateGroup {
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub wasted_bytes: u64,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub items: Vec<CleanerDuplicateItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerDuplicatesResponse {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub min_size: u64,
    #[serde(default)]
    pub scanned_files: usize,
    #[serde(default)]
    pub candidate_files: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub scan_ms: u64,
    #[serde(default)]
    pub groups: Vec<CleanerDuplicateGroup>,
    #[serde(default)]
    pub total_groups: usize,
    #[serde(default)]
    pub total_wasted_bytes: u64,
}

// Cleaner Phase 2 (Windows safe leftover cleaner) types

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerLeftoverEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub modified_ms: u64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub confidence: String,
    #[serde(default)]
    pub matched_app: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerOrphanEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub install_location: String,
    #[serde(default)]
    pub uninstall_string: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub registry_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CleanerLeftoversResponse {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub scanned_roots: Vec<String>,
    #[serde(default)]
    pub installed_apps: usize,
    #[serde(default)]
    pub orphan_entries: Vec<CleanerOrphanEntry>,
    #[serde(default)]
    pub orphan_entries_total: usize,
    #[serde(default)]
    pub entries: Vec<CleanerLeftoverEntry>,
    #[serde(default)]
    pub entries_total: usize,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub scan_ms: u64,
}

// ---------------------------------------------------------------------------
// Performance (Task Manager) types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceCpu {
    #[serde(default)]
    pub usage_percent: f64,
    #[serde(default)]
    pub logical_cores: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceMemory {
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub used_bytes: u64,
    #[serde(default)]
    pub available_bytes: u64,
    #[serde(default)]
    pub usage_percent: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceDisk {
    #[serde(default)]
    pub mount: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub used_bytes: u64,
    #[serde(default)]
    pub free_bytes: u64,
    #[serde(default)]
    pub usage_percent: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceNetwork {
    #[serde(default)]
    pub rx_bytes_per_sec: u64,
    #[serde(default)]
    pub tx_bytes_per_sec: u64,
    #[serde(default)]
    pub total_rx_bytes: u64,
    #[serde(default)]
    pub total_tx_bytes: u64,
    #[serde(default)]
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceBattery {
    #[serde(default)]
    pub present: bool,
    #[serde(default)]
    pub percent: Option<u8>,
    #[serde(default)]
    pub charging: bool,
    #[serde(default)]
    pub plugged_in: bool,
    #[serde(default)]
    pub time_remaining_sec: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceSnapshot {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub timestamp_ms: u64,
    #[serde(default)]
    pub sample_ms: u64,
    #[serde(default)]
    pub cpu: PerformanceCpu,
    #[serde(default)]
    pub memory: PerformanceMemory,
    #[serde(default)]
    pub disks: Vec<PerformanceDisk>,
    #[serde(default)]
    pub network: PerformanceNetwork,
    #[serde(default)]
    pub battery: Option<PerformanceBattery>,
    #[serde(default)]
    pub temperature_c: Option<f64>,
}

// ---------------------------------------------------------------------------
// Performance Phase 2 — Windows deep tools types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformancePortEntry {
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub local_address: String,
    #[serde(default)]
    pub local_port: u64,
    #[serde(default)]
    pub pid: u64,
    #[serde(default)]
    pub process_name: String,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformancePortsResponse {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub ports: Vec<PerformancePortEntry>,
    #[serde(default)]
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceLockEntry {
    #[serde(default)]
    pub process_name: String,
    #[serde(default)]
    pub pid: u64,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceLocksResponse {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub locks: Vec<PerformanceLockEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceStartupEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub entry_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerformanceStartupResponse {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub items: Vec<PerformanceStartupEntry>,
    #[serde(default)]
    pub total: usize,
}
