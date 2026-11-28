use dioxus::html::{FileData, HasFileData};
use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::{BackendHealthState, Route};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

fn get_available_targets(filename: &str) -> Vec<&'static str> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        // Documents
        "pdf" => vec!["docx", "pptx", "txt"],
        "docx" | "doc" => vec!["pdf", "pptx", "txt", "md"],
        "pptx" | "ppt" => vec!["pdf", "docx", "txt", "md"],
        "txt" => vec!["pdf", "pptx", "docx", "md"],
        "md" => vec!["pdf", "pptx", "docx", "html", "txt"],
        // Images
        "png" => vec!["webp", "jpg", "pdf", "bmp", "ico"],
        "jpg" | "jpeg" => vec!["webp", "png", "pdf", "bmp", "ico"],
        "webp" => vec!["png", "jpg", "pdf", "bmp", "ico"],
        "bmp" => vec!["png", "webp", "jpg", "pdf", "ico"],
        "tiff" => vec!["png", "webp", "jpg", "pdf"],
        "gif" => vec!["png", "webp", "jpg", "pdf", "mp4"],
        "ico" => vec!["png", "webp", "jpg"],
        // Spreadsheets & Data
        "csv" => vec!["xlsx", "json", "html"],
        "json" => vec!["csv", "txt"],
        // Video / Audio (Media Extraction & Transcoding)
        "mp4" | "mkv" | "mov" | "avi" | "webm" => vec!["mp3", "wav", "aac", "flac", "ogg", "gif", "mp4"],
        "mp3" => vec!["wav", "aac", "flac", "ogg"],
        "wav" => vec!["mp3", "aac", "flac", "ogg"],
        "aac" => vec!["mp3", "wav", "flac", "ogg"],
        "flac" => vec!["mp3", "wav", "aac", "ogg"],
        "ogg" => vec!["mp3", "wav", "aac", "flac"],
        "m4a" => vec!["mp3", "wav", "flac"],
        _ => vec![],
    }
}

fn get_default_target(filename: &str) -> Option<&'static str> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "pdf" => Some("docx"),
        "docx" | "doc" | "pptx" | "ppt" | "txt" | "md" => Some("pdf"),
        "png" | "jpg" | "jpeg" | "bmp" | "tiff" => Some("webp"),
        "webp" | "ico" | "gif" => Some("png"),
        "csv" => Some("xlsx"),
        "json" => Some("csv"),
        "mp4" | "mkv" | "mov" | "avi" | "webm" => Some("mp3"),
        "mp3" => Some("wav"),
        "wav" | "aac" | "flac" | "ogg" | "m4a" => Some("mp3"),
        _ => None,
    }
}

#[component]
pub fn Home() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let health_state = use_context::<BackendHealthState>();
    let mut media_count = use_signal(|| None::<usize>);
    let mut note_count = use_signal(|| None::<usize>);

    // Filee-style Quick convert state right on Home
    let mut quick_file = use_signal(|| None::<FileData>);
    let mut quick_name = use_signal(String::new);
    let mut quick_target = use_signal(|| None::<String>);
    let mut quick_dragging = use_signal(|| false);
    let mut quick_converting = use_signal(|| false);
    let mut quick_result = use_signal(|| None::<(String, String)>);

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            if let Ok(list) = api.list_media().await {
                media_count.set(Some(
                    list.video.len() + list.audio.len() + list.image.len(),
                ));
            }
            if let Ok(items) = api.list_vault().await {
                note_count.set(Some(count_notes(&items)));
            }
        });
    });

    let health_info = health_state.health.read().clone();
    let (status_badge_text, is_online, _caps) = match health_info {
        Some(Ok(ref h)) => (
            format!("API v{} Ready", h.version),
            true,
            h.capabilities.clone(),
        ),
        Some(Err(_)) => (
            "Backend Offline — Run app.py".to_string(),
            false,
            Default::default(),
        ),
        None => (
            "Connecting to local services…".to_string(),
            false,
            Default::default(),
        ),
    };

    let media_count_display = media_count()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());
    let vault_count_display = note_count()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());

    let current_quick_name = quick_name.read().clone();
    let available_targets = get_available_targets(&current_quick_name);

    rsx! {
        div { class: "cockpit-overview",
            header { class: "cockpit-strip",
                div { class: "cockpit-strip-title",
                    h1 { "FastMojo Studio" }
                    p { "Offline file conversion, hardware-accelerated media playback, and connected Markdown notes." }
                }
                div { class: "cockpit-metrics",
                    div { class: "metric-chip",
                        span { class: if is_online { "status-dot pulse" } else { "status-dot offline" } }
                        span { "{status_badge_text}" }
                    }
                    div { class: "metric-chip",
                        span { class: "metric-num", "{media_count_display}" }
                        span { class: "metric-lbl", "Media" }
                    }
                    div { class: "metric-chip",
                        span { class: "metric-num", "{vault_count_display}" }
                        span { class: "metric-lbl", "Notes" }
                    }
                }
            }

            div { class: "cockpit-split",
                // Left Dock: Direct Action Quick File Converter
                section { class: "home-quick-convert-card",
                    div { class: "quick-convert-header",
                        div {
                            h2 { "Quick File Conversion" }
                            p { "Drop any document, image, audio, video, or spreadsheet for local conversion." }
                        }
                        div { class: "engine-status-row",
                            span { class: "engine-pill ready", "DOCX / PDF" }
                            span { class: "engine-pill ready", "IMG" }
                            span { class: "engine-pill ready", "FFmpeg" }
                        }
                    }

                if quick_file.read().is_none() {
                    div {
                        class: if quick_dragging() { "quick-dropzone active" } else { "quick-dropzone" },
                        ondragover: move |e| {
                            e.prevent_default();
                            quick_dragging.set(true);
                        },
                        ondragleave: move |_| quick_dragging.set(false),
                        ondrop: move |e| {
                            e.prevent_default();
                            quick_dragging.set(false);
                            if let Some(file) = e.files().into_iter().next() {
                                let name = file.name();
                                quick_name.set(name.clone());
                                if let Some(target) = get_default_target(&name) {
                                    quick_target.set(Some(target.to_string()));
                                }
                                quick_file.set(Some(file));
                                quick_result.set(None);
                            }
                        },
                        label { class: "quick-drop-label",
                            input {
                                class: "sr-only",
                                r#type: "file",
                                accept: ".pdf,.docx,.doc,.pptx,.ppt,.txt,.md,.png,.jpg,.jpeg,.webp,.bmp,.tiff,.gif,.ico,.csv,.json,.mp4,.mkv,.mov,.avi,.webm,.mp3,.wav,.aac,.flac,.ogg,.m4a",
                                onchange: move |e| {
                                    if let Some(file) = e.files().into_iter().next() {
                                        let name = file.name();
                                        quick_name.set(name.clone());
                                        if let Some(target) = get_default_target(&name) {
                                            quick_target.set(Some(target.to_string()));
                                        }
                                        quick_file.set(Some(file));
                                        quick_result.set(None);
                                    }
                                },
                            }
                            div { class: "quick-drop-content",
                                Icon { kind: IconKind::Upload, size: 36 }
                                div { class: "quick-drop-prompt",
                                    strong { "Click or drag any file here to convert" }
                                    span { "Documents, Images, Media Audio/Video, Spreadsheets & Data" }
                                }
                            }
                        }
                    }
                } else {
                    div { class: "filee-home-card",
                        div { class: "filee-card-header",
                            div { class: "filee-source-info",
                                span { class: "filee-format-badge",
                                    "{current_quick_name.rsplit('.').next().unwrap_or(\"\").to_uppercase()}"
                                }
                                div { class: "filee-name-group",
                                    strong { class: "filee-filename", "{current_quick_name}" }
                                    span { class: "filee-ready-hint", "File ready — select target format below" }
                                }
                            }
                            button {
                                class: "btn-ghost sm",
                                onclick: move |_| {
                                    quick_file.set(None);
                                    quick_name.set(String::new());
                                    quick_target.set(None);
                                    quick_result.set(None);
                                },
                                "Change File"
                            }
                        }

                        // Target Format Selector Pills
                        div { class: "filee-target-section",
                            div { class: "target-label-row",
                                strong { "Convert this file to:" }
                                if let Some(target) = quick_target.read().as_ref() {
                                    span { class: "active-target-hint", "Selected format: {target.to_uppercase()}" }
                                }
                            }

                            if available_targets.is_empty() {
                                div { class: "target-empty-alert",
                                    "No conversion targets available for this file extension."
                                }
                            } else {
                                div { class: "filee-format-pills",
                                    for &target in &available_targets {
                                        {
                                            let target_str = target.to_string();
                                            let is_active = quick_target.read().as_deref() == Some(target);
                                            rsx! {
                                                button {
                                                    key: "{target}",
                                                    class: if is_active { "filee-pill active" } else { "filee-pill" },
                                                    onclick: move |_| {
                                                        quick_target.set(Some(target_str.clone()));
                                                    },
                                                    span { class: "pill-name", "{target.to_uppercase()}" }
                                                    if is_active {
                                                        span { class: "pill-check", "✓" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "filee-action-row",
                            button {
                                class: "btn-primary",
                                disabled: quick_converting() || quick_target.read().is_none(),
                                onclick: move |_| {
                                    let api = api.clone();
                                    let file = quick_file.read().clone();
                                    let target_fmt = quick_target.read().clone();
                                    if let Some(f) = file {
                                        quick_converting.set(true);
                                        quick_result.set(None);
                                        spawn(async move {
                                            let result = match f.read_bytes().await {
                                                Ok(bytes) => api.convert_file_bytes(&f.name(), bytes.to_vec(), target_fmt).await,
                                                Err(e) => Err(format!("Could not read file: {e}")),
                                            };
                                            quick_converting.set(false);
                                            match result {
                                                Ok(resp) if resp.success => {
                                                    let name = resp.filename.unwrap_or_else(|| "document".to_string());
                                                    let dir = resp.direction.unwrap_or_else(|| "Converted".to_string());
                                                    quick_result.set(Some((name.clone(), dir)));
                                                    toast.success(format!("Successfully converted: {name}"));
                                                }
                                                Ok(resp) => {
                                                    let err = resp.error.unwrap_or_else(|| "Conversion failed".to_string());
                                                    toast.error(err);
                                                }
                                                Err(err) => {
                                                    toast.error(err);
                                                }
                                            }
                                        });
                                    }
                                },
                                if quick_converting() {
                                    Icon { kind: IconKind::Refresh, size: 16 }
                                    span { "Converting Locally…" }
                                } else if let Some(target) = quick_target.read().as_ref() {
                                    Icon { kind: IconKind::Convert, size: 16 }
                                    span { "Convert to {target.to_uppercase()}" }
                                } else {
                                    Icon { kind: IconKind::Convert, size: 16 }
                                    span { "Select Target Format" }
                                }
                            }

                            button {
                                class: "btn-ghost",
                                disabled: quick_converting(),
                                onclick: move |_| {
                                    quick_file.set(None);
                                    quick_name.set(String::new());
                                    quick_target.set(None);
                                    quick_result.set(None);
                                },
                                "Cancel"
                            }
                        }

                        if let Some((filename, direction)) = quick_result.read().clone() {
                            {
                                let dl_url = api.convert_download_url(&filename);
                                rsx! {
                                    div { class: "alert-banner success",
                                        Icon { kind: IconKind::Check, size: 20 }
                                        div { class: "alert-content",
                                            strong { "Conversion Complete: {direction}" }
                                            p { "{filename}" }
                                        }
                                        a {
                                            class: "btn-primary sm",
                                            href: "{dl_url}",
                                            download: "{filename}",
                                            Icon { kind: IconKind::Download, size: 14 }
                                            span { "Download Output" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                }

                // Right Dock: Three Workspaces Stack
                aside { class: "workspaces-dock",
                    div { class: "dock-section-header",
                        h2 { "Workspaces" }
                        span { "3 Tools" }
                    }

                    div { class: "workspaces-grid",
                        Link { class: "workspace-card convert-suite", to: Route::Convert {},
                            div { class: "workspace-card-icon convert",
                                Icon { kind: IconKind::Convert, size: 20 }
                            }
                            div { class: "workspace-card-body",
                                h3 { "Universal Converter" }
                                p { "Batch PDF, DOCX, Images, FFmpeg media extraction & XLSX export." }
                            }
                            span { class: "card-arrow",
                                Icon { kind: IconKind::ArrowUpRight, size: 16 }
                            }
                        }

                        Link { class: "workspace-card media-suite", to: Route::Media {},
                            div { class: "workspace-card-icon media",
                                Icon { kind: IconKind::Media, size: 20 }
                            }
                            div { class: "workspace-card-body",
                                h3 { "Media Studio" }
                                p { "1.43:1 Cinema theater player, 200% audio EQ, image zoom & NAS sync." }
                            }
                            span { class: "card-arrow",
                                Icon { kind: IconKind::ArrowUpRight, size: 16 }
                            }
                        }

                        Link { class: "workspace-card vault-suite", to: Route::Vault {},
                            div { class: "workspace-card-icon vault",
                                Icon { kind: IconKind::Vault, size: 20 }
                            }
                            div { class: "workspace-card-body",
                                h3 { "Knowledge Vault" }
                                p { "Markdown split editor, [[wikilinks]], backlinks & interactive graph." }
                            }
                            span { class: "card-arrow",
                                Icon { kind: IconKind::ArrowUpRight, size: 16 }
                            }
                        }
                    }

                    div { class: "cockpit-utility-row",
                        Link { class: "button secondary sm", to: Route::Tutorial {},
                            Icon { kind: IconKind::File, size: 14 }
                            span { "Manual & Shortcuts" }
                        }
                        Link { class: "button ghost sm", to: Route::Settings {},
                            Icon { kind: IconKind::Settings, size: 14 }
                            span { "Server & Cloud" }
                        }
                    }
                }
            }
        }
    }
}

fn count_notes(items: &[crate::api::VaultItem]) -> usize {
    items.iter().fold(0, |acc, item| {
        let self_count = usize::from(item.item_type == "file");
        let child_count = item.children.as_deref().map(count_notes).unwrap_or(0);
        acc + self_count + child_count
    })
}
