use dioxus::html::{FileData, HasFileData};
use dioxus::prelude::*;

use crate::api::{use_api_client, ConvertedFile};
use crate::app::{BackendHealthState, HandoffState, PendingHandoff, Route};
use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::pdf_tools::ScanToPdfPanel;
use crate::pages::pdf_workbench::PdfWorkbenchPanel;

#[derive(Clone, Copy, PartialEq)]
enum StudioTab {
    Convert,
    Workbench,
    ScanPdf,
}

#[derive(Clone, PartialEq)]
pub enum QueueItemStatus {
    Ready,
    Converting {
        job_id: Option<String>,
        progress: u8,
        stage: String,
    },
    Success { filename: String, direction: String },
    Error(String),
}

#[derive(Clone, PartialEq)]
pub struct QueueItem {
    pub id: usize,
    pub file: FileData,
    pub name: String,
    pub size: u64,
    pub target_format: String,
    pub status: QueueItemStatus,
}

#[derive(Clone, PartialEq)]
pub struct PresetItem {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub category: &'static str,
    pub target: &'static str,
    pub icon: IconKind,
}

const PRESETS: &[PresetItem] = &[
    PresetItem {
        id: "pdf_docx",
        title: "PDF → Word",
        desc: "Convert PDF to editable DOCX",
        category: "Documents",
        target: "docx",
        icon: IconKind::File,
    },
    PresetItem {
        id: "doc_pdf",
        title: "DOCX / PPTX → PDF",
        desc: "Publish documents to PDF",
        category: "Documents",
        target: "pdf",
        icon: IconKind::File,
    },
    PresetItem {
        id: "img_jpg",
        title: "Image → JPG",
        desc: "Universal compressed JPG (PNG ↔ JPG)",
        category: "Images",
        target: "jpg",
        icon: IconKind::Image,
    },
    PresetItem {
        id: "img_png",
        title: "Image → PNG",
        desc: "Lossless crisp image output",
        category: "Images",
        target: "png",
        icon: IconKind::Image,
    },
    PresetItem {
        id: "img_webp",
        title: "Image → WebP",
        desc: "Modern compact web image",
        category: "Images",
        target: "webp",
        icon: IconKind::Image,
    },
    PresetItem {
        id: "img_ico",
        title: "Image → Favicon ICO",
        desc: "Multi-size app & browser icon",
        category: "Images",
        target: "ico",
        icon: IconKind::Image,
    },
    PresetItem {
        id: "extract_mp3",
        title: "Video/Audio → MP3",
        desc: "Extract universal audio track",
        category: "Audio & Video",
        target: "mp3",
        icon: IconKind::Music,
    },
    PresetItem {
        id: "extract_wav",
        title: "Audio → Lossless WAV",
        desc: "Full quality uncompressed audio",
        category: "Audio & Video",
        target: "wav",
        icon: IconKind::Music,
    },
    PresetItem {
        id: "video_gif",
        title: "Video → Animated GIF",
        desc: "10fps social animation loop",
        category: "Audio & Video",
        target: "gif",
        icon: IconKind::Video,
    },
    PresetItem {
        id: "csv_xlsx",
        title: "CSV → Excel XLSX",
        desc: "Structured workbook with sheets",
        category: "Data & Sheets",
        target: "xlsx",
        icon: IconKind::Grid,
    },
    PresetItem {
        id: "csv_json",
        title: "CSV → JSON",
        desc: "Export table rows as JSON array",
        category: "Data & Sheets",
        target: "json",
        icon: IconKind::Grid,
    },
    PresetItem {
        id: "arch_zip",
        title: "Compress / Repack → ZIP",
        desc: "Convert TAR/7Z/RAR or pack files into ZIP",
        category: "Archives",
        target: "zip",
        icon: IconKind::Archive,
    },
    PresetItem {
        id: "arch_targz",
        title: "Archive → TAR.GZ",
        desc: "Gzip-compressed TAR archive",
        category: "Archives",
        target: "tar.gz",
        icon: IconKind::Archive,
    },
    PresetItem {
        id: "data_yaml",
        title: "Data → YAML",
        desc: "JSON / TOML / XML / CSV / XLSX to YAML",
        category: "Data & Sheets",
        target: "yaml",
        icon: IconKind::Grid,
    },
    PresetItem {
        id: "data_toml",
        title: "Data → TOML",
        desc: "JSON / YAML / XML / CSV to TOML",
        category: "Data & Sheets",
        target: "toml",
        icon: IconKind::Grid,
    },
    PresetItem {
        id: "vid_apng",
        title: "Video → Animated APNG",
        desc: "Lossless animated PNG clip via FFmpeg",
        category: "Media & Audio",
        target: "apng",
        icon: IconKind::Video,
    },
    PresetItem {
        id: "sub_srt",
        title: "Subtitles → SRT",
        desc: "VTT / ASS / SSA / SAMI / LRC to SRT",
        category: "Documents",
        target: "srt",
        icon: IconKind::Subtitles,
    },
    PresetItem {
        id: "ebook_pdf",
        title: "EPUB / RTF → PDF",
        desc: "E-Book & Rich Text to clean PDF",
        category: "Documents",
        target: "pdf",
        icon: IconKind::File,
    },
];

fn extract_ext_compound(filename: &str) -> String {
    let lower = filename.to_lowercase();
    for comp in [".tar.gz", ".tar.bz2", ".tar.xz"] {
        if lower.ends_with(comp) {
            return comp.trim_start_matches('.').to_string();
        }
    }
    filename.rsplit('.').next().unwrap_or("").to_lowercase()
}

fn get_available_targets(filename: &str) -> Vec<&'static str> {
    let ext = extract_ext_compound(filename);
    match ext.as_str() {
        // Documents
        "pdf" => vec!["docx", "pptx", "txt", "zip", "tar.gz"],
        "docx" => vec!["pdf", "pptx", "txt", "md", "zip", "tar.gz"],
        "pptx" | "ppt" => vec!["pdf", "docx", "txt", "md", "zip", "tar.gz"],
        "txt" => vec!["pdf", "pptx", "docx", "md", "zip", "tar.gz"],
        "md" => vec!["pdf", "pptx", "docx", "html", "txt", "zip", "tar.gz"],
        // Images
        "png" => vec!["webp", "jpg", "pdf", "bmp", "ico", "zip", "tar.gz"],
        "jpg" | "jpeg" => vec!["webp", "png", "pdf", "bmp", "ico", "zip", "tar.gz"],
        "webp" => vec!["png", "jpg", "pdf", "bmp", "ico", "zip", "tar.gz"],
        "bmp" => vec!["png", "webp", "jpg", "pdf", "ico", "zip", "tar.gz"],
        "tiff" => vec!["png", "webp", "jpg", "pdf", "zip", "tar.gz"],
        "gif" => vec!["png", "webp", "jpg", "pdf", "mp4", "apng", "zip", "tar.gz"],
        "apng" => vec!["gif", "mp4", "webm", "mov", "png", "webp", "zip", "tar.gz"],
        "ico" => vec!["png", "webp", "jpg", "zip", "tar.gz"],
        // Spreadsheets & Structured Data
        "csv" => vec!["xlsx", "json", "jsonl", "yaml", "toml", "xml", "html", "zip", "tar.gz"],
        "xlsx" => vec!["csv", "json", "jsonl", "yaml", "toml", "xml", "html", "zip", "tar.gz"],
        "json" => vec!["jsonl", "yaml", "toml", "xml", "csv", "xlsx", "txt", "zip", "tar.gz"],
        "jsonl" | "ndjson" => vec!["json", "yaml", "toml", "xml", "csv", "xlsx", "txt", "zip", "tar.gz"],
        "yaml" | "yml" => vec!["json", "jsonl", "toml", "xml", "csv", "xlsx", "txt", "zip", "tar.gz"],
        "toml" => vec!["json", "jsonl", "yaml", "xml", "csv", "xlsx", "txt", "zip", "tar.gz"],
        "xml" => vec!["json", "jsonl", "yaml", "toml", "csv", "xlsx", "txt", "zip", "tar.gz"],
        // Video / Audio (Media Extraction & Transcoding — no invalid self-targets)
        "mp4" => vec!["webm", "mov", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a", "zip", "tar.gz"],
        "mkv" => vec!["mp4", "webm", "mov", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a", "zip", "tar.gz"],
        "mov" => vec!["mp4", "webm", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a", "zip", "tar.gz"],
        "avi" => vec!["mp4", "webm", "mov", "mkv", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a", "zip", "tar.gz"],
        "webm" => vec!["mp4", "mov", "mkv", "avi", "gif", "apng", "mp3", "m4a", "wav", "aac", "flac", "ogg", "mp4a", "zip", "tar.gz"],
        "mp3" => vec!["wav", "aac", "flac", "ogg", "m4a", "mp4a", "zip", "tar.gz"],
        "wav" => vec!["mp3", "aac", "flac", "ogg", "m4a", "mp4a", "zip", "tar.gz"],
        "aac" => vec!["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "zip", "tar.gz"],
        "flac" => vec!["mp3", "wav", "aac", "ogg", "m4a", "mp4a", "zip", "tar.gz"],
        "ogg" => vec!["mp3", "wav", "aac", "flac", "m4a", "mp4a", "zip", "tar.gz"],
        "m4a" => vec!["mp3", "wav", "aac", "flac", "ogg", "mp4a", "zip", "tar.gz"],
        "mp4a" => vec!["mp3", "wav", "aac", "flac", "ogg", "m4a", "zip", "tar.gz"],
        // Archives
        "zip" => vec!["tar.gz", "tar.bz2", "tar.xz", "tar"],
        "tar" => vec!["zip", "tar.gz", "tar.bz2", "tar.xz"],
        "tar.gz" | "tgz" => vec!["zip", "tar", "tar.bz2", "tar.xz"],
        "tar.bz2" | "tbz2" => vec!["zip", "tar", "tar.gz", "tar.xz"],
        "tar.xz" | "txz" => vec!["zip", "tar", "tar.gz", "tar.bz2"],
        "7z" | "rar" => vec!["zip", "tar.gz", "tar.bz2", "tar"],
        // Subtitles
        "srt" => vec!["vtt", "ass", "ssa", "smi", "lrc", "txt", "zip", "tar.gz"],
        "vtt" => vec!["srt", "ass", "ssa", "smi", "lrc", "txt", "zip", "tar.gz"],
        "ass" => vec!["srt", "vtt", "ssa", "smi", "lrc", "txt", "zip", "tar.gz"],
        "ssa" => vec!["srt", "vtt", "ass", "smi", "lrc", "txt", "zip", "tar.gz"],
        "smi" | "sami" => vec!["srt", "vtt", "ass", "ssa", "lrc", "txt", "zip", "tar.gz"],
        "lrc" => vec!["srt", "vtt", "ass", "ssa", "smi", "txt", "zip", "tar.gz"],
        // E-Books & Rich Text
        "epub" | "rtf" => vec!["pdf", "txt", "md", "html", "zip", "tar.gz"],
        _ => vec![],
    }
}

fn get_default_target(filename: &str) -> Option<&'static str> {
    let ext = extract_ext_compound(filename);
    match ext.as_str() {
        "pdf" => Some("docx"),
        "docx" | "pptx" | "ppt" | "txt" | "md" => Some("pdf"),
        "png" | "bmp" | "tiff" => Some("jpg"),
        "jpg" | "jpeg" | "webp" | "ico" | "gif" => Some("png"),
        "csv" => Some("xlsx"),
        "xlsx" => Some("csv"),
        "json" => Some("yaml"),
        "jsonl" | "ndjson" | "yaml" | "yml" | "toml" | "xml" => Some("json"),
        "apng" => Some("gif"),
        "mp4" | "mkv" | "mov" | "avi" | "webm" => Some("mp3"),
        "mp3" => Some("wav"),
        "wav" | "aac" | "flac" | "ogg" | "m4a" | "mp4a" => Some("mp3"),
        "zip" => Some("tar.gz"),
        "tar" | "tar.gz" | "tgz" | "tar.bz2" | "tbz2" | "tar.xz" | "txz" | "7z" | "rar" => Some("zip"),
        "srt" => Some("vtt"),
        "vtt" | "ass" | "ssa" | "smi" | "sami" | "lrc" => Some("srt"),
        "epub" | "rtf" => Some("pdf"),
        _ => None,
    }
}

fn get_file_category_icon(filename: &str) -> IconKind {
    let ext = extract_ext_compound(filename);
    match ext.as_str() {
        "pdf" | "docx" | "pptx" | "ppt" | "txt" | "md" | "epub" | "rtf" => IconKind::File,
        "srt" | "vtt" | "ass" | "ssa" | "smi" | "sami" | "lrc" => IconKind::Subtitles,
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "gif" | "ico" => IconKind::Image,
        "csv" | "xlsx" | "json" | "jsonl" | "ndjson" | "yaml" | "yml" | "toml" | "xml" => IconKind::Grid,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "apng" => IconKind::Video,
        "mp3" | "wav" | "aac" | "flac" | "ogg" | "m4a" | "mp4a" => IconKind::Music,
        "zip" | "tar" | "tar.gz" | "tgz" | "tar.bz2" | "tbz2" | "tar.xz" | "txz" | "7z" | "rar" => IconKind::Archive,
        _ => IconKind::File,
    }
}

const ACCEPTED_INPUT_FORMATS: &[&str] = &[
    "pdf", "docx", "pptx", "ppt", "txt", "md",
    "png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif", "ico",
    "csv", "xlsx", "json", "jsonl", "ndjson", "yaml", "yml", "toml", "xml",
    "mp4", "mkv", "mov", "avi", "webm", "apng",
    "mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a",
    "zip", "tar", "tar.gz", "tgz", "tar.bz2", "tbz2", "tar.xz", "txz", "7z", "rar",
    "srt", "vtt", "ass", "ssa", "smi", "sami", "lrc",
    "epub", "rtf",
];

fn enqueue_files(
    files: Vec<FileData>,
    mut next_id: Signal<usize>,
    mut queue: Signal<Vec<QueueItem>>,
    preferred: Option<&str>,
) {
    let mut current_id = next_id();
    let mut new_items = Vec::new();
    for file in files {
        let name = file.name();
        let size = file.size();
        let avail = get_available_targets(&name);
        let default_tgt = preferred
            .filter(|p| avail.contains(p))
            .map(str::to_string)
            .or_else(|| get_default_target(&name).map(str::to_string))
            .unwrap_or_else(|| "pdf".to_string());
        new_items.push(QueueItem {
            id: current_id,
            file,
            name,
            size,
            target_format: default_tgt,
            status: QueueItemStatus::Ready,
        });
        current_id += 1;
    }
    next_id.set(current_id);
    queue.with_mut(|q| q.extend(new_items));
}

async fn execute_convert_job(
    api: crate::api::client::ApiClient,
    mut queue: Signal<Vec<QueueItem>>,
    mut history: Signal<Vec<ConvertedFile>>,
    mut toast: crate::components::toast::ToastState,
    item_id: usize,
    fname: String,
    file: FileData,
    target_fmt: String,
    quality: u32,
    scale: u32,
    bitrate: String,
) -> bool {
    queue.with_mut(|q_list| {
        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
            t.status = QueueItemStatus::Converting {
                job_id: None,
                progress: 5,
                stage: "Reading file…".to_string(),
            };
        }
    });

    let bytes = match file.read_bytes().await {
        Ok(b) => b.to_vec(),
        Err(err) => {
            let msg = err.to_string();
            queue.with_mut(|q_list| {
                if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                    t.status = QueueItemStatus::Error(msg);
                }
            });
            return false;
        }
    };

    let submit = api
        .convert_submit_job(
            &fname,
            bytes,
            Some(target_fmt),
            Some(quality),
            Some(scale),
            Some(bitrate),
        )
        .await;

    let job_id = match submit {
        Ok(res) if res.success && res.job_id.is_some() => res.job_id.unwrap(),
        Ok(res) => {
            let err = res.error.unwrap_or_else(|| "Failed to queue job".to_string());
            toast.error(&err);
            queue.with_mut(|q_list| {
                if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                    t.status = QueueItemStatus::Error(err);
                }
            });
            return false;
        }
        Err(err) => {
            toast.error(&err);
            queue.with_mut(|q_list| {
                if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                    t.status = QueueItemStatus::Error(err);
                }
            });
            return false;
        }
    };

    queue.with_mut(|q_list| {
        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
            t.status = QueueItemStatus::Converting {
                job_id: Some(job_id.clone()),
                progress: 15,
                stage: "Queued…".to_string(),
            };
        }
    });

    let mut transient_errs = 0u8;
    for _ in 0..720 {
        let _ = document::eval("new Promise(r => setTimeout(r, 250))").await;
        match api.convert_job_status(&job_id).await {
            Ok(st) if st.success => {
                transient_errs = 0;
                match st.status.as_str() {
                "completed" => {
                    let out = st.filename.unwrap_or_else(|| fname.clone());
                    let dir = st.direction.unwrap_or_else(|| "Converted".to_string());
                    toast.success(format!("Converted: {out}"));
                    queue.with_mut(|q_list| {
                        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                            t.status = QueueItemStatus::Success {
                                filename: out,
                                direction: dir,
                            };
                        }
                    });
                    if let Ok(list) = api.list_converted().await {
                        history.set(list.files);
                    }
                    return true;
                }
                "cancelled" => {
                    queue.with_mut(|q_list| {
                        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                            t.status = QueueItemStatus::Error("Cancelled by user".to_string());
                        }
                    });
                    return false;
                }
                "failed" => {
                    let err = st.error.unwrap_or_else(|| "Conversion failed".to_string());
                    toast.error(&err);
                    queue.with_mut(|q_list| {
                        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                            t.status = QueueItemStatus::Error(err);
                        }
                    });
                    return false;
                }
                _ => {
                    let prog = st.progress.max(15).min(95);
                    let stage_txt = if st.stage.is_empty() {
                        "Converting locally…".to_string()
                    } else {
                        st.stage
                    };
                    queue.with_mut(|q_list| {
                        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                            t.status = QueueItemStatus::Converting {
                                job_id: Some(job_id.clone()),
                                progress: prog,
                                stage: stage_txt,
                            };
                        }
                    });
                }
            }
            }
            Ok(st) => {
                let err = st.error.unwrap_or_else(|| "Job status error".to_string());
                queue.with_mut(|q_list| {
                    if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                        t.status = QueueItemStatus::Error(err);
                    }
                });
                return false;
            }
            Err(err) => {
                transient_errs += 1;
                if transient_errs < 3 {
                    continue;
                }
                queue.with_mut(|q_list| {
                    if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
                        t.status = QueueItemStatus::Error(err);
                    }
                });
                return false;
            }
        }
    }

    let _ = api.convert_cancel_job(&job_id).await;
    queue.with_mut(|q_list| {
        if let Some(t) = q_list.iter_mut().find(|i| i.id == item_id) {
            t.status = QueueItemStatus::Error("Conversion timed out".to_string());
        }
    });
    false
}

#[component]
pub fn Convert() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let health_state = use_context::<BackendHealthState>();
    let mut handoff = use_context::<HandoffState>();
    let nav = use_navigator();

    let mut studio_tab = use_signal(|| StudioTab::Convert);
    let mut queue = use_signal(Vec::<QueueItem>::new);
    let mut next_id = use_signal(|| 1usize);
    let mut dragging = use_signal(|| false);
    let mut active_category = use_signal(|| "All");
    let mut quality_opt = use_signal(|| 85u32);
    let mut scale_opt = use_signal(|| 100u32);
    let mut bitrate_opt = use_signal(|| "192k".to_string());
    let mut show_options = use_signal(|| false);
    let mut show_presets = use_signal(|| false);
    let mut preferred_target = use_signal(|| None::<String>);
    let mut radial_target_ids = use_signal(Vec::<usize>::new);
    let mut radial_auto_convert = use_signal(|| true);
    let mut is_batch_converting = use_signal(|| false);
    let mut history = use_signal(Vec::<ConvertedFile>::new);
    let mut history_preview = use_signal(|| Option::<(String, String, u64)>::None);

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            if let Ok(resp) = api.list_converted().await {
                history.set(resp.files);
            }
        });
    });

    use_effect(move || {
        let _tab = studio_tab();
        spawn(async move {
            let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.staggerCards('.convert-layout > *, .pdfcraft-workbench');");
        });
    });

    let caps = health_state
        .health
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|h| h.capabilities.clone())
        .unwrap_or_default();

    let categories = ["All", "Documents", "Images", "Audio & Video", "Data & Sheets"];

    let queue_len = queue.read().len();
    let has_completed = queue
        .read()
        .iter()
        .any(|i| matches!(i.status, QueueItemStatus::Success { .. }));

    rsx! {
        section { class: "workspace-page",
            // Compact Studio Page Header
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "File & PDF Studio" }
                    p { "Convert files, combine scans into PDF, merge, split, number pages, sign, and run offline OCR." }
                }
                div { class: "capability-pills",
                    span {
                        class: if caps.pdf_to_docx { "badge badge-success" } else { "badge badge-warning" },
                        title: if caps.pdf_to_docx { "PyPDF2 & python-docx ready" } else { "Install python-docx / PyPDF2 for PDF ↔ Word" },
                        "PDF ↔ Word"
                    }
                    span {
                        class: if caps.pdf_editor { "badge badge-success" } else { "badge badge-warning" },
                        title: if caps.pdf_editor { "pypdf & ReportLab ready" } else { "PDF editing engine unavailable" },
                        "PDF Editor"
                    }
                    span {
                        class: if caps.ocr { "badge badge-success" } else { "badge badge-warning" },
                        title: if caps.ocr { "On-device OCR ready" } else { "Install Tesseract or use Windows OCR" },
                        "Offline OCR"
                    }
                    span {
                        class: if caps.ffmpeg { "badge badge-success" } else { "badge badge-warning" },
                        title: if caps.ffmpeg { "FFmpeg CLI available" } else { "FFmpeg not found on PATH" },
                        "FFmpeg"
                    }
                }
            }

            // Studio Workspace Mode Switcher
            div { class: "studio-mode-bar",
                button {
                    class: if studio_tab() == StudioTab::Convert { "studio-mode-btn active" } else { "studio-mode-btn" },
                    onclick: move |_| studio_tab.set(StudioTab::Convert),
                    Icon { kind: IconKind::Convert, size: 15 }
                    span { "Format Converter" }
                }
                button {
                    class: if studio_tab() == StudioTab::Workbench { "studio-mode-btn active" } else { "studio-mode-btn" },
                    onclick: move |_| studio_tab.set(StudioTab::Workbench),
                    Icon { kind: IconKind::Grid, size: 15 }
                    span { "PDF Workbench (All-in-One)" }
                }
                button {
                    class: if studio_tab() == StudioTab::ScanPdf { "studio-mode-btn active" } else { "studio-mode-btn" },
                    onclick: move |_| studio_tab.set(StudioTab::ScanPdf),
                    Icon { kind: IconKind::Camera, size: 15 }
                    span { "Scan & Image → PDF" }
                }
            }

            if studio_tab() == StudioTab::Workbench {
                PdfWorkbenchPanel {
                    on_complete: {
                        let api = api.clone();
                        move |_| {
                            let api = api.clone();
                            spawn(async move {
                                if let Ok(list) = api.list_converted().await {
                                    history.set(list.files);
                                }
                            });
                        }
                    },
                }
            } else {
            // Main Layout: Active Studio Panel on left, Conversion History on right
            div { class: "convert-layout",
                if studio_tab() == StudioTab::Convert {
                    div { class: "tool-panel filee-converter-box",
                    div { class: "panel-header-row",
                        div { class: "panel-title-with-count",
                            h2 { "Convert Files" }
                            if queue_len > 0 {
                                span { class: "queue-count-badge", "{queue_len} file(s)" }
                            }
                        }

                        div { class: "queue-top-actions",
                            button {
                                class: if show_presets() { "btn-secondary sm" } else { "btn-ghost sm" },
                                onclick: move |_| show_presets.set(!show_presets()),
                                Icon { kind: IconKind::Layers, size: 14 }
                                span { "More Presets" }
                            }
                            button {
                                class: if show_options() { "btn-secondary sm" } else { "btn-ghost sm" },
                                onclick: move |_| show_options.set(!show_options()),
                                Icon { kind: IconKind::Sliders, size: 14 }
                                span { "Quality" }
                            }
                            if queue_len > 0 {
                                button {
                                    class: "btn-ghost sm danger",
                                    disabled: is_batch_converting(),
                                    onclick: move |_| {
                                        queue.set(Vec::new());
                                    },
                                    Icon { kind: IconKind::Trash, size: 14 }
                                    span { "Clear" }
                                }
                            }
                        }
                    }

                    // Quick Presets Strip directly above Dropzone
                    div { class: "quick-presets-strip",
                        span { class: "quick-presets-label", "Quick target:" }
                        for &(pid, plabel, ptgt) in &[
                            ("pdf_docx", "PDF → Word", "docx"),
                            ("img_jpg", "Image → JPG", "jpg"),
                            ("img_webp", "Image → WebP", "webp"),
                            ("extract_mp3", "Media → MP3", "mp3"),
                            ("arch_zip", "To ZIP", "zip"),
                        ] {
                            {
                                let is_pref = preferred_target().as_deref() == Some(ptgt);
                                let tgt_s = ptgt.to_string();
                                rsx! {
                                    button {
                                        key: "{pid}",
                                        class: if is_pref { "quick-preset-chip active" } else { "quick-preset-chip" },
                                        onclick: move |_| {
                                            preferred_target.set(Some(tgt_s.clone()));
                                            let mut updated = 0usize;
                                            queue.with_mut(|q| {
                                                for item in q.iter_mut() {
                                                    if get_available_targets(&item.name).contains(&ptgt) {
                                                        item.target_format = tgt_s.clone();
                                                        updated += 1;
                                                    }
                                                }
                                            });
                                            if updated > 0 {
                                                toast.success(format!("Switched {updated} queued file(s) to {}", tgt_s.to_uppercase()));
                                            } else {
                                                toast.info(format!("Next compatible files will convert to {}", tgt_s.to_uppercase()));
                                            }
                                        },
                                        "{plabel}"
                                    }
                                }
                            }
                        }
                        if let Some(ref pt) = preferred_target() {
                            button {
                                class: "quick-preset-clear",
                                title: "Reset to smart per-file default",
                                onclick: move |_| preferred_target.set(None),
                                "Default: {pt.to_uppercase()} ×"
                            }
                        }
                    }

                    // Dropzone supporting multiple files (Dropzone-first per Concept A & B)
                    {
                        let accept_attr = ACCEPTED_INPUT_FORMATS
                            .iter()
                            .map(|ext| format!(".{ext}"))
                            .collect::<Vec<_>>()
                            .join(",");
                        let chip_labels: Vec<String> = ACCEPTED_INPUT_FORMATS
                            .iter()
                            .filter(|e| !matches!(**e, "doc" | "ppt" | "jpeg"))
                            .map(|e| e.to_uppercase())
                            .collect();

                        rsx! {
                            label {
                                class: if dragging() { "file-drop drag-active" } else { "file-drop" },
                                ondragover: move |e| {
                                    e.prevent_default();
                                    dragging.set(true);
                                },
                                ondragleave: move |_| dragging.set(false),
                                ondrop: move |e| {
                                    e.prevent_default();
                                    dragging.set(false);
                                    let pref = preferred_target();
                                    let prev_len = queue.read().len();
                                    enqueue_files(e.files(), next_id, queue, pref.as_deref());
                                    if queue.read().len() > prev_len {
                                        let added_ids: Vec<usize> = queue
                                            .read()
                                            .iter()
                                            .skip(prev_len)
                                            .filter(|i| !get_available_targets(&i.name).is_empty())
                                            .map(|i| i.id)
                                            .collect();
                                        if !added_ids.is_empty() {
                                            radial_target_ids.set(added_ids);
                                        }
                                    }
                                },
                                input {
                                    class: "sr-only",
                                    r#type: "file",
                                    multiple: true,
                                    accept: "{accept_attr}",
                                    onchange: move |event| {
                                        let pref = preferred_target();
                                        let prev_len = queue.read().len();
                                        enqueue_files(event.files(), next_id, queue, pref.as_deref());
                                        if queue.read().len() > prev_len {
                                            let added_ids: Vec<usize> = queue
                                                .read()
                                                .iter()
                                                .skip(prev_len)
                                                .filter(|i| !get_available_targets(&i.name).is_empty())
                                                .map(|i| i.id)
                                                .collect();
                                            if !added_ids.is_empty() {
                                                radial_target_ids.set(added_ids);
                                            }
                                        }
                                    },
                                }
                                span { class: "file-drop-blueprint",
                                    BlueprintGraphic { kind: BlueprintKind::DropStack }
                                }
                                strong { "Drag & Drop Files Here" }
                                span { class: "file-drop-subtext",
                                    "or click to browse · multiple files supported"
                                }
                            }

                            // Supported Formats Chips Row derived from ACCEPTED_INPUT_FORMATS
                            div { class: "supported-formats-row",
                                span { class: "supported-formats-label", "Supported Formats:" }
                                for fmt_lbl in chip_labels {
                                    span { key: "{fmt_lbl}", class: "format-chip", "{fmt_lbl}" }
                                }
                            }
                        }
                    }

                    if show_presets() {
                        div { class: "filee-presets-section",
                            div { class: "presets-header-row",
                                div { class: "presets-title-group",
                                    Icon { kind: IconKind::Layers, size: 16 }
                                    strong { "Quick Conversion Presets" }
                                }
                                div { class: "presets-category-tabs",
                                    for cat in categories {
                                        {
                                            let cat_str = cat;
                                            let is_active = active_category() == cat_str;
                                            rsx! {
                                                button {
                                                    key: "{cat_str}",
                                                    class: if is_active { "cat-tab active" } else { "cat-tab" },
                                                    onclick: move |_| active_category.set(cat_str),
                                                    "{cat_str}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "presets-grid",
                                for preset in PRESETS {
                                    {
                                        let p = preset.clone();
                                        let is_visible = active_category() == "All" || active_category() == p.category;
                                        if is_visible {
                                            rsx! {
                                                div {
                                                    key: "{p.id}",
                                                    class: "preset-card",
                                                    onclick: {
                                                        let target_fmt = p.target.to_string();
                                                        let mut toast = toast.clone();
                                                        move |_| {
                                                            let target = target_fmt.clone();
                                                            let mut updated_count = 0;
                                                            queue.with_mut(|q| {
                                                                for item in q.iter_mut() {
                                                                    let avail = get_available_targets(&item.name);
                                                                    if avail.contains(&target.as_str()) {
                                                                        item.target_format = target.clone();
                                                                        updated_count += 1;
                                                                    }
                                                                }
                                                            });
                                                            let target_up = target.to_uppercase();
                                                            preferred_target.set(Some(target.clone()));
                                                            if updated_count > 0 {
                                                                toast.success(format!("Applied {target_up} preset to {updated_count} queued file(s)"));
                                                            } else {
                                                                toast.info(format!("Next compatible files will convert to {target_up}"));
                                                            }
                                                        }
                                                    },
                                                    div { class: "preset-icon-badge",
                                                        Icon { kind: p.icon, size: 18 }
                                                    }
                                                    div { class: "preset-card-text",
                                                        strong { class: "preset-title", "{p.title}" }
                                                        span { class: "preset-desc", "{p.desc}" }
                                                    }
                                                    span { class: "preset-arrow", "➔" }
                                                }
                                            }
                                        } else {
                                            rsx! {}
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if show_options() {
                        div { class: "options-drawer",
                            div { class: "option-group",
                                label {
                                    strong { "Image Quality: {quality_opt}%" }
                                    span { class: "option-hint", "Applies to WebP and JPEG exports" }
                                }
                                input {
                                    r#type: "range",
                                    min: "30",
                                    max: "100",
                                    value: "{quality_opt}",
                                    oninput: move |e| {
                                        if let Ok(val) = e.value().parse::<u32>() {
                                            quality_opt.set(val);
                                        }
                                    },
                                }
                            }

                            div { class: "option-group",
                                label {
                                    strong { "Image Scale / Resize: {scale_opt}%" }
                                    span { class: "option-hint", "Downscale dimensions for web performance" }
                                }
                                div { class: "scale-pills",
                                    for &scale_val in &[100u32, 75u32, 50u32, 25u32] {
                                        {
                                            let is_sel = scale_opt() == scale_val;
                                            rsx! {
                                                button {
                                                    key: "{scale_val}",
                                                    class: if is_sel { "filee-pill sm active" } else { "filee-pill sm" },
                                                    onclick: move |_| scale_opt.set(scale_val),
                                                    if scale_val == 100 { "100% (Original)" } else { "{scale_val}%" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "option-group",
                                label {
                                    strong { "Audio Extraction Bitrate: {bitrate_opt}" }
                                    span { class: "option-hint", "Audio quality when converting Video or Audio" }
                                }
                                div { class: "scale-pills",
                                    for &br in &["128k", "192k", "320k"] {
                                        {
                                            let is_sel = bitrate_opt() == br;
                                            rsx! {
                                                button {
                                                    key: "{br}",
                                                    class: if is_sel { "filee-pill sm active" } else { "filee-pill sm" },
                                                    onclick: move |_| bitrate_opt.set(br.to_string()),
                                                    match br {
                                                        "128k" => "128 kbps (Voice/Light)",
                                                        "192k" => "192 kbps (Standard)",
                                                        "320k" => "320 kbps (High Fidelity)",
                                                        _ => br,
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Queue Cards List
                    if queue_len > 0 {
                        div { class: "queue-cards-container",
                            for item in queue.read().clone() {
                                {
                                    let it = item.clone();
                                    let item_id = it.id;
                                    let avail_targets = get_available_targets(&it.name);
                                    let cat_icon = get_file_category_icon(&it.name);
                                    let ext_label = it.name.rsplit('.').next().unwrap_or("").to_uppercase();

                                    rsx! {
                                        div { key: "{item_id}", class: "queue-item-card",
                                            div { class: "queue-item-header",
                                                div { class: "queue-item-identity",
                                                    div { class: "queue-ext-badge", "{ext_label}" }
                                                    div { class: "queue-item-meta",
                                                        strong { class: "queue-item-name", title: "{it.name}", "{it.name}" }
                                                        span { class: "queue-item-status-hint",
                                                            if it.size > 0 {
                                                                span { class: "queue-item-size", "{format_size(it.size)} · " }
                                                            }
                                                            match &it.status {
                                                                QueueItemStatus::Ready => rsx! { span { class: "status-ready", "Ready to convert" } },
                                                                QueueItemStatus::Converting { progress, stage, .. } => rsx! {
                                                                    span { class: "status-converting", "{stage} ({progress}%)" }
                                                                },
                                                                QueueItemStatus::Success { direction, .. } => rsx! { span { class: "status-done", "✓ {direction}" } },
                                                                QueueItemStatus::Error(err) => rsx! { span { class: "status-err", "⚠️ {err}" } },
                                                            }
                                                        }
                                                    }
                                                }

                                                div { class: "queue-item-actions",
                                                    // Cancel active job
                                                    if let QueueItemStatus::Converting { job_id: Some(jid), .. } = &it.status {
                                                        {
                                                            let api = api.clone();
                                                            let cancel_id = jid.clone();
                                                            rsx! {
                                                                button {
                                                                    class: "btn-secondary sm",
                                                                    title: "Cancel job",
                                                                    onclick: move |_| {
                                                                        let api = api.clone();
                                                                        let jid = cancel_id.clone();
                                                                        let mut ts = toast;
                                                                        spawn(async move {
                                                                            if let Err(err) = api.convert_cancel_job(&jid).await {
                                                                                ts.error(format!("Cancel failed: {err}"));
                                                                            }
                                                                        });
                                                                    },
                                                                    Icon { kind: IconKind::Close, size: 13 }
                                                                    span { "Cancel" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    // Individual convert button
                                                    if matches!(it.status, QueueItemStatus::Ready | QueueItemStatus::Error(_)) {
                                                        button {
                                                            class: "btn-primary sm",
                                                            disabled: is_batch_converting(),
                                                            onclick: {
                                                                let api = api.clone();
                                                                let it_name = it.name.clone();
                                                                let it_file = it.file.clone();
                                                                let target_fmt = it.target_format.clone();
                                                                let quality = quality_opt();
                                                                let scale = scale_opt();
                                                                let bitrate = bitrate_opt();
                                                                let toast = toast.clone();
                                                                move |_| {
                                                                    let api = api.clone();
                                                                    let fname = it_name.clone();
                                                                    let file = it_file.clone();
                                                                    let t_fmt = target_fmt.clone();
                                                                    let br = bitrate.clone();
                                                                    let toast = toast.clone();
                                                                    spawn(async move {
                                                                        let _ = execute_convert_job(
                                                                            api, queue, history, toast, item_id, fname, file, t_fmt, quality, scale, br,
                                                                        ).await;
                                                                    });
                                                                }
                                                            },
                                                            Icon { kind: IconKind::Convert, size: 14 }
                                                            span { "Convert" }
                                                        }
                                                    }

                                                    // If success, provide direct download & 3-in-1 workspace handoff
                                                    if let QueueItemStatus::Success { filename, .. } = &it.status {
                                                        {
                                                            let dl_url = api.convert_download_url(filename);
                                                            let fname_dl = filename.clone();
                                                            let fname_play = filename.clone();
                                                            let fname_vault = filename.clone();
                                                            let is_media = is_playable_media_file(&fname_dl);
                                                            let is_note = is_vault_note_file(&fname_dl);
                                                            rsx! {
                                                                if is_media {
                                                                    button {
                                                                        class: "btn-secondary sm",
                                                                        title: "Play or view in Media Theatre",
                                                                        onclick: {
                                                                            let nav = nav.clone();
                                                                            move |_| {
                                                                                handoff.pending.set(PendingHandoff {
                                                                                    media_filename: Some(fname_play.clone()),
                                                                                    ..Default::default()
                                                                                });
                                                                                nav.push(Route::Media {});
                                                                            }
                                                                        },
                                                                        Icon { kind: IconKind::Play, size: 14 }
                                                                        span { "Play" }
                                                                    }
                                                                }
                                                                if is_note {
                                                                    button {
                                                                        class: "btn-secondary sm",
                                                                        title: "Save text/Markdown output to Knowledge Vault",
                                                                        onclick: {
                                                                            let api = api.clone();
                                                                            let nav = nav.clone();
                                                                            move |_| {
                                                                                let api = api.clone();
                                                                                let nav = nav.clone();
                                                                                let f = fname_vault.clone();
                                                                                spawn(async move {
                                                                                    if let Ok(bytes) = api.download_converted_bytes(&f).await {
                                                                                        let body = String::from_utf8_lossy(&bytes).to_string();
                                                                                        let stem = f.rsplit_once('.').map(|(s, _)| s).unwrap_or(&f).to_string();
                                                                                        handoff.pending.set(PendingHandoff {
                                                                                            vault_note_title: Some(stem),
                                                                                            vault_note_body: Some(body),
                                                                                            ..Default::default()
                                                                                        });
                                                                                        nav.push(Route::Vault {});
                                                                                    }
                                                                                });
                                                                            }
                                                                        },
                                                                        Icon { kind: IconKind::Vault, size: 14 }
                                                                        span { "Vault" }
                                                                    }
                                                                }
                                                                a {
                                                                    class: "btn-primary sm dl-btn",
                                                                    href: "{dl_url}",
                                                                    download: "{fname_dl}",
                                                                    Icon { kind: IconKind::Download, size: 14 }
                                                                    span { "Download" }
                                                                }
                                                            }
                                                        }
                                                    }

                                                    // Remove item button
                                                    button {
                                                        class: "icon-button sm danger",
                                                        title: "Remove from queue",
                                                        disabled: is_batch_converting(),
                                                        onclick: move |_| {
                                                            queue.with_mut(|q| q.retain(|i| i.id != item_id));
                                                        },
                                                        Icon { kind: IconKind::Trash, size: 14 }
                                                    }
                                                }
                                            }

                                            // Target format pills for this item
                                            if let QueueItemStatus::Converting { progress, .. } = &it.status {
                                                div { class: "queue-progress-track",
                                                    div {
                                                        class: "queue-progress-fill",
                                                        style: "width: {progress}%;",
                                                    }
                                                }
                                            }
                                            if !avail_targets.is_empty() {
                                                div { class: "queue-target-row",
                                                    span { class: "target-kicker", "Target:" }
                                                    button {
                                                        class: "filee-pill sm",
                                                        title: "Open Radial Format Wheel",
                                                        onclick: move |_| radial_target_ids.set(vec![item_id]),
                                                        "◎ Wheel"
                                                    }
                                                    div { class: "target-pills-wrap",
                                                        for &tgt in &avail_targets {
                                                            {
                                                                let is_selected = it.target_format == tgt;
                                                                let tgt_str = tgt.to_string();
                                                                rsx! {
                                                                    button {
                                                                        key: "{tgt}",
                                                                        class: if is_selected { "filee-pill sm active" } else { "filee-pill sm" },
                                                                        onclick: move |_| {
                                                                            let new_tgt = tgt_str.clone();
                                                                            queue.with_mut(|q| {
                                                                                if let Some(target) = q.iter_mut().find(|i| i.id == item_id) {
                                                                                    target.target_format = new_tgt;
                                                                                    if matches!(target.status, QueueItemStatus::Success { .. } | QueueItemStatus::Error(_)) {
                                                                                        target.status = QueueItemStatus::Ready;
                                                                                    }
                                                                                }
                                                                            });
                                                                        },
                                                                        span { "{tgt.to_uppercase()}" }
                                                                        if is_selected {
                                                                            span { class: "pill-check", "✓" }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Batch Action Bar at bottom of queue
                        div { class: "batch-action-bar",
                            button {
                                class: "btn-primary lg batch-convert-btn",
                                disabled: is_batch_converting(),
                                onclick: {
                                    let api = api.clone();
                                    let quality = quality_opt();
                                    let scale = scale_opt();
                                    let bitrate = bitrate_opt();
                                    let mut toast = toast.clone();
                                    move |_| {
                                        let items = queue.read().clone();
                                        if items.is_empty() { return; }
                                        is_batch_converting.set(true);
                                        let api = api.clone();
                                        let mut toast = toast.clone();
                                        let q = quality;
                                        let s = scale;
                                        let br = bitrate.clone();

                                        spawn(async move {
                                            let mut success_count = 0;
                                            let mut fail_count = 0;

                                            for item in items {
                                                if matches!(item.status, QueueItemStatus::Success { .. }) {
                                                    continue;
                                                }
                                                let ok = execute_convert_job(
                                                    api.clone(),
                                                    queue,
                                                    history,
                                                    toast.clone(),
                                                    item.id,
                                                    item.name.clone(),
                                                    item.file.clone(),
                                                    item.target_format.clone(),
                                                    q,
                                                    s,
                                                    br.clone(),
                                                ).await;
                                                if ok {
                                                    success_count += 1;
                                                } else {
                                                    fail_count += 1;
                                                }
                                            }

                                            is_batch_converting.set(false);
                                            if let Ok(list) = api.list_converted().await {
                                                history.set(list.files);
                                            }

                                            if success_count > 0 {
                                                toast.success(format!("Batch conversion complete! {success_count} files converted successfully."));
                                            }
                                            if fail_count > 0 {
                                                toast.error(format!("{fail_count} files encountered errors."));
                                            }
                                        });
                                    }
                                },
                                if is_batch_converting() {
                                    Icon { kind: IconKind::Refresh, size: 18 }
                                    span { "Batch Converting Queue…" }
                                } else {
                                    Icon { kind: IconKind::Convert, size: 18 }
                                    span { "Convert All ({queue_len} files)" }
                                }
                            }

                            // Download All as ZIP button
                            if has_completed || !history.read().is_empty() {
                                a {
                                    class: "btn-secondary lg zip-batch-btn",
                                    href: "{api.convert_batch_zip_url()}",
                                    download: "FastMojo_Batch_Converted.zip",
                                    title: "Download all converted files in a single ZIP",
                                    Icon { kind: IconKind::Archive, size: 18 }
                                    span { "Download All (ZIP)" }
                                }
                            }

                            if has_completed {
                                button {
                                    class: "btn-ghost sm",
                                    onclick: move |_| {
                                        queue.with_mut(|q| q.retain(|i| !matches!(i.status, QueueItemStatus::Success { .. })));
                                    },
                                    "Clear Completed"
                                }
                            }
                        }
                    }
                    }
                } else {
                    div { class: "tool-panel",
                        ScanToPdfPanel {
                            on_complete: {
                                let api = api.clone();
                                move |_| {
                                    let api = api.clone();
                                    spawn(async move {
                                        if let Ok(list) = api.list_converted().await {
                                            history.set(list.files);
                                        }
                                    });
                                }
                            },
                        }
                    }
                }

                // History Panel
                aside { class: "tool-panel history-panel",
                    div { class: "panel-header-row",
                        div { class: "panel-title-with-count",
                            h2 { "Conversion History" }
                            if !history.read().is_empty() {
                                span { class: "queue-count-badge", "{history.read().len()}" }
                            }
                        }
                        div { class: "history-header-actions",
                            if !history.read().is_empty() {
                                a {
                                    class: "icon-button sm",
                                    href: "{api.convert_batch_zip_url()}",
                                    download: "FastMojo_Batch_Converted.zip",
                                    title: "Download all history as ZIP archive",
                                    Icon { kind: IconKind::Archive, size: 15 }
                                }
                            }
                            button {
                                class: "icon-button sm",
                                title: "Refresh history",
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        let api = api.clone();
                                        spawn(async move {
                                            if let Ok(list) = api.list_converted().await {
                                                history.set(list.files);
                                            }
                                        });
                                    }
                                },
                                Icon { kind: IconKind::Refresh, size: 15 }
                            }
                        }
                    }

                    if history.read().is_empty() {
                        div { class: "empty-panel compact",
                            Icon { kind: IconKind::File, size: 28 }
                            p { "Converted outputs will appear here for instant download or batch ZIP export." }
                        }
                    } else {
                        div { class: "history-list",
                            for item in history.read().clone() {
                                {
                                    let fname = item.filename.clone();
                                    let fname_del = fname.clone();
                                    let dl_url = api.convert_download_url(&fname);
                                    let size_str = format_size(item.size);
                                    let cat_icon = get_file_category_icon(&fname);
                                    rsx! {
                                        div { key: "{fname}", class: "history-item",
                                            div {
                                                class: "history-info",
                                                style: "cursor: pointer;",
                                                role: "button",
                                                tabindex: "0",
                                                title: "Tap to preview",
                                                onclick: {
                                                    let pf_name = fname.clone();
                                                    let pf_url = dl_url.clone();
                                                    let pf_size = item.size;
                                                    move |_| {
                                                        history_preview.set(Some((pf_name.clone(), pf_url.clone(), pf_size)));
                                                    }
                                                },
                                                Icon { kind: cat_icon, size: 16 }
                                                div {
                                                    div { class: "history-name", title: "{fname}", "{fname}" }
                                                    div { class: "history-meta", "{size_str}" }
                                                }
                                            }
                                            div { class: "history-actions",
                                                if is_playable_media_file(&fname) {
                                                    button {
                                                        class: "icon-button sm",
                                                        title: "Open in Media Theatre",
                                                        onclick: {
                                                            let fname_play = fname.clone();
                                                            let nav = nav.clone();
                                                            move |_| {
                                                                handoff.pending.set(PendingHandoff {
                                                                    media_filename: Some(fname_play.clone()),
                                                                    ..Default::default()
                                                                });
                                                                nav.push(Route::Media {});
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Play, size: 14 }
                                                    }
                                                }
                                                if is_vault_note_file(&fname) {
                                                    button {
                                                        class: "icon-button sm",
                                                        title: "Save to Knowledge Vault",
                                                        onclick: {
                                                            let api = api.clone();
                                                            let nav = nav.clone();
                                                            let fname_v = fname.clone();
                                                            move |_| {
                                                                let api = api.clone();
                                                                let nav = nav.clone();
                                                                let f = fname_v.clone();
                                                                spawn(async move {
                                                                    if let Ok(bytes) = api.download_converted_bytes(&f).await {
                                                                        let body = String::from_utf8_lossy(&bytes).to_string();
                                                                        let stem = f.rsplit_once('.').map(|(s, _)| s).unwrap_or(&f).to_string();
                                                                        handoff.pending.set(PendingHandoff {
                                                                            vault_note_title: Some(stem),
                                                                            vault_note_body: Some(body),
                                                                            ..Default::default()
                                                                        });
                                                                        nav.push(Route::Vault {});
                                                                    }
                                                                });
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Vault, size: 14 }
                                                    }
                                                }
                                                a {
                                                    class: "icon-button sm",
                                                    href: "{dl_url}",
                                                    download: "{fname}",
                                                    title: "Download file",
                                                    Icon { kind: IconKind::Download, size: 14 }
                                                }
                                                button {
                                                    class: "icon-button sm danger",
                                                    title: "Delete from server",
                                                    onclick: {
                                                        let api = api.clone();
                                                        let mut toast = toast.clone();
                                                        move |_| {
                                                            let target = fname_del.clone();
                                                            let api = api.clone();
                                                            let mut toast = toast.clone();
                                                            spawn(async move {
                                                                match api.delete_converted(&target).await {
                                                                    Ok(_) => {
                                                                        toast.success(format!("Removed {target}"));
                                                                        if let Ok(list) = api.list_converted().await {
                                                                            history.set(list.files);
                                                                        }
                                                                    }
                                                                    Err(err) => toast.error(err),
                                                                }
                                                            });
                                                        }
                                                    },
                                                    Icon { kind: IconKind::Trash, size: 14 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            }

            {
                let rad_ids = radial_target_ids();
                let rad_items: Vec<QueueItem> = queue
                    .read()
                    .iter()
                    .filter(|i| rad_ids.contains(&i.id))
                    .cloned()
                    .collect();
                if let Some(rad_item) = rad_items.first().cloned() {
                    let batch_count = rad_items.len();
                    let targets = get_available_targets(&rad_item.name);
                    let slice_targets: Vec<&'static str> = targets;
                    let count = slice_targets.len().max(1);
                    let step_deg = 360.0 / (count as f64);
                    let gap_deg = if count > 1 { 2.0 } else { 0.0 };
                    let ext_badge = extract_ext_compound(&rad_item.name).to_uppercase();
                    let cat_icon = get_file_category_icon(&rad_item.name);
                    let wheel_theme = match cat_icon {
                        IconKind::Video | IconKind::Music => "radial-picker-stage theme-media",
                        IconKind::Grid => "radial-picker-stage theme-data",
                        IconKind::Archive => "radial-picker-stage theme-archive",
                        _ => "radial-picker-stage",
                    };
                    let label_cls = if count > 10 { "radial-wedge-label is-compact" } else { "radial-wedge-label" };
                    let center_title = if batch_count > 1 {
                        format!("{batch_count} files queued")
                    } else if rad_item.name.chars().count() > 16 {
                        let s: String = rad_item.name.chars().take(14).collect();
                        format!("{s}…")
                    } else {
                        rad_item.name.clone()
                    };
                    let center_ext = format!("{batch_count} {ext_badge}");
                    rsx! {
                        div {
                            class: "radial-picker-backdrop",
                            tabindex: "0",
                            onclick: move |_| radial_target_ids.set(Vec::new()),
                            onkeydown: move |e| {
                                if e.key() == Key::Escape {
                                    radial_target_ids.set(Vec::new());
                                }
                            },
                            div {
                                class: "{wheel_theme}",
                                onclick: move |e| e.stop_propagation(),
                                svg {
                                    class: "radial-picker-svg",
                                    view_box: "0 0 420 420",
                                    for (idx, &tgt) in slice_targets.iter().enumerate() {
                                        {
                                            let start_a = -90.0 + (idx as f64) * step_deg + gap_deg / 2.0;
                                            let end_a = -90.0 + ((idx + 1) as f64) * step_deg - gap_deg / 2.0;
                                            let mid_a = (start_a + end_a) / 2.0;
                                            let d_path = radial_wedge_path(210.0, 210.0, 76.0, 192.0, start_a, end_a);
                                            let (lx, ly) = radial_polar(210.0, 210.0, 136.0, mid_a);
                                            let is_sel = rad_item.target_format == tgt;
                                            let tgt_str = tgt.to_string();
                                            let tgt_lbl = tgt.to_uppercase();
                                            let ids_apply = rad_ids.clone();
                                            let api_w = api.clone();
                                            let q_w = quality_opt();
                                            let s_w = scale_opt();
                                            let br_w = bitrate_opt();
                                            let auto_go = radial_auto_convert();
                                            let mut toast_w = toast.clone();
                                            rsx! {
                                                g {
                                                    key: "rw-{tgt}",
                                                    class: if is_sel { "radial-slice selected" } else { "radial-slice" },
                                                    onclick: move |_| {
                                                        let nt = tgt_str.clone();
                                                        let mut to_convert = Vec::<QueueItem>::new();
                                                        queue.with_mut(|q| {
                                                            for it in q.iter_mut().filter(|i| ids_apply.contains(&i.id)) {
                                                                if get_available_targets(&it.name).contains(&nt.as_str()) {
                                                                    it.target_format = nt.clone();
                                                                    if matches!(it.status, QueueItemStatus::Success { .. } | QueueItemStatus::Error(_)) {
                                                                        it.status = QueueItemStatus::Ready;
                                                                    }
                                                                    to_convert.push(it.clone());
                                                                }
                                                            }
                                                        });
                                                        let updated = to_convert.len();
                                                        radial_target_ids.set(Vec::new());
                                                        if auto_go && !to_convert.is_empty() {
                                                            let api_c = api_w.clone();
                                                            let mut toast_c = toast_w.clone();
                                                            let br_c = br_w.clone();
                                                            let tgt_lbl_c = tgt_lbl.clone();
                                                            is_batch_converting.set(true);
                                                            spawn(async move {
                                                                let mut ok_n = 0usize;
                                                                for it in to_convert {
                                                                    if execute_convert_job(
                                                                        api_c.clone(),
                                                                        queue,
                                                                        history,
                                                                        toast_c.clone(),
                                                                        it.id,
                                                                        it.name.clone(),
                                                                        it.file.clone(),
                                                                        it.target_format.clone(),
                                                                        q_w,
                                                                        s_w,
                                                                        br_c.clone(),
                                                                    ).await {
                                                                        ok_n += 1;
                                                                    }
                                                                }
                                                                is_batch_converting.set(false);
                                                                if ok_n > 0 {
                                                                    toast_c.success(format!("Converted {ok_n} file(s) to {tgt_lbl_c}"));
                                                                }
                                                            });
                                                        } else {
                                                            toast_w.success(format!("Set {} for {} file(s)", tgt_lbl, updated));
                                                        }
                                                    },
                                                    path {
                                                        class: "radial-wedge",
                                                        d: "{d_path}",
                                                    }
                                                    text {
                                                        class: "{label_cls}",
                                                        x: "{lx:.1}",
                                                        y: "{ly:.1}",
                                                        "{tgt_lbl}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                div { class: "radial-center-hub",
                                    Icon { kind: cat_icon, size: 26 }
                                    span { class: "radial-center-ext", "{center_ext}" }
                                    strong { class: "radial-center-name", title: "{rad_item.name}", "{center_title}" }
                                    span { class: "radial-center-hint", "Tap outside" }
                                }
                                button {
                                    class: if radial_auto_convert() { "radial-auto-pill active" } else { "radial-auto-pill" },
                                    onclick: move |_| radial_auto_convert.set(!radial_auto_convert()),
                                    if radial_auto_convert() { "⚡ Auto-convert on click: ON" } else { "⚡ Auto-convert on click: OFF" }
                                }
                            }
                        }
                    }
                } else {
                    rsx! {}
                }
            }

            if let Some((pv_name, pv_url, pv_size)) = history_preview() {
                {
                    let ext = pv_name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                    let is_img = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "avif" | "heic");
                    let is_vid = matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi" | "m4v");
                    let is_aud = matches!(ext.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac");
                    let pv_sz = format_size(pv_size);
                    rsx! {
                        div {
                            class: "modal-backdrop gdoc-backdrop is-fullscreen",
                            role: "dialog",
                            aria_modal: "true",
                            onclick: move |_| history_preview.set(None),
                            div {
                                class: "gdoc-shell is-fullscreen",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "gdoc-topbar",
                                    button {
                                        class: "gdoc-icon-btn",
                                        r#type: "button",
                                        aria_label: "Close preview",
                                        onclick: move |_| history_preview.set(None),
                                        Icon { kind: IconKind::ChevronLeft, size: 22 }
                                    }
                                    div { class: "gdoc-title-wrap",
                                        div { class: "gdoc-title", "{pv_name}" }
                                        div { class: "gdoc-subtitle", "{pv_sz}" }
                                    }
                                    a {
                                        class: "gdoc-icon-btn",
                                        href: "{pv_url}",
                                        download: "{pv_name}",
                                        title: "Download",
                                        Icon { kind: IconKind::Download, size: 20 }
                                    }
                                }
                                div { class: "gdoc-body",
                                    if is_img {
                                        div { class: "fs-quicklook-media is-full-photo",
                                            img { class: "fs-quicklook-image", src: "{pv_url}", alt: "{pv_name}" }
                                        }
                                    } else if is_vid {
                                        div { class: "fs-quicklook-media is-full-photo",
                                            video { class: "fs-quicklook-video", src: "{pv_url}", controls: true, autoplay: true, playsinline: true, style: "max-width:100%;max-height:100%;" }
                                        }
                                    } else if is_aud {
                                        div { class: "fs-quicklook-media is-full-photo", style: "flex-direction:column;gap:18px;padding:24px;",
                                            Icon { kind: IconKind::Music, size: 48 }
                                            p { style: "color:#f1f5f9;font-weight:600;text-align:center;word-break:break-word;", "{pv_name}" }
                                            audio { src: "{pv_url}", controls: true, autoplay: true, style: "width:min(360px,92%);" }
                                        }
                                    } else {
                                        div { class: "fs-quicklook-media is-full-photo", style: "flex-direction:column;gap:14px;padding:24px;",
                                            Icon { kind: IconKind::File, size: 48 }
                                            p { style: "color:#e2e8f0;font-weight:600;text-align:center;word-break:break-word;", "{pv_name}" }
                                            a {
                                                class: "btn-primary",
                                                href: "{pv_url}",
                                                download: "{pv_name}",
                                                Icon { kind: IconKind::Download, size: 16 }
                                                span { "Download / Open" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn radial_polar(cx: f64, cy: f64, r: f64, deg: f64) -> (f64, f64) {
    let rad = deg.to_radians();
    (cx + r * rad.cos(), cy + r * rad.sin())
}

fn radial_wedge_path(cx: f64, cy: f64, r_in: f64, r_out: f64, start_deg: f64, end_deg: f64) -> String {
    let (x1, y1) = radial_polar(cx, cy, r_out, start_deg);
    let (x2, y2) = radial_polar(cx, cy, r_out, end_deg);
    let (x3, y3) = radial_polar(cx, cy, r_in, end_deg);
    let (x4, y4) = radial_polar(cx, cy, r_in, start_deg);
    let large = if (end_deg - start_deg) > 180.0 { 1 } else { 0 };
    format!(
        "M {x1:.2} {y1:.2} A {r_out:.2} {r_out:.2} 0 {large} 1 {x2:.2} {y2:.2} L {x3:.2} {y3:.2} A {r_in:.2} {r_in:.2} 0 {large} 0 {x4:.2} {y4:.2} Z"
    )
}

fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "Unknown size".to_string();
    }
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn is_playable_media_file(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "png" | "jpg" | "jpeg" | "webp" | "gif"
    )
}

fn is_vault_note_file(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "txt" | "md")
}
