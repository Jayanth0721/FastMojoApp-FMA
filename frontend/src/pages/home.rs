use dioxus::html::{FileData, HasFileData};
use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::Route;
use crate::components::icons::{Icon, IconKind};
use crate::components::logo::Logo;
use crate::components::toast::use_toast;
use crate::path_display::friendly_storage_path;

#[derive(Clone, PartialEq)]
struct RecentEntry {
    name: String,
    kind: &'static str, // "converted" or "media"
    ext: String,
    size: u64,
}

fn get_available_targets(filename: &str) -> Vec<&'static str> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "pdf" => vec!["docx", "pptx", "txt"],
        "docx" | "doc" => vec!["pdf", "pptx", "txt", "md"],
        "pptx" | "ppt" => vec!["pdf", "docx", "txt", "md"],
        "txt" => vec!["pdf", "pptx", "docx", "md"],
        "md" => vec!["pdf", "pptx", "docx", "html", "txt"],
        "png" => vec!["webp", "jpg", "pdf", "bmp", "ico"],
        "jpg" | "jpeg" => vec!["webp", "png", "pdf", "bmp", "ico"],
        "webp" => vec!["png", "jpg", "pdf", "bmp", "ico"],
        "bmp" => vec!["png", "webp", "jpg", "pdf", "ico"],
        "tiff" => vec!["png", "webp", "jpg", "pdf"],
        "gif" => vec!["png", "webp", "jpg", "pdf", "mp4"],
        "ico" => vec!["png", "webp", "jpg"],
        "csv" => vec!["xlsx", "json", "html"],
        "json" => vec!["csv", "txt"],
        "mp4" | "mkv" | "mov" | "avi" | "webm" => vec!["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "gif", "mp4"],
        "mp3" => vec!["wav", "aac", "flac", "ogg", "m4a", "mp4a"],
        "wav" => vec!["mp3", "aac", "flac", "ogg", "m4a", "mp4a"],
        "aac" => vec!["mp3", "wav", "flac", "ogg", "m4a", "mp4a"],
        "flac" => vec!["mp3", "wav", "aac", "ogg", "m4a", "mp4a"],
        "ogg" => vec!["mp3", "wav", "aac", "flac", "m4a", "mp4a"],
        "m4a" => vec!["mp3", "wav", "aac", "flac", "ogg", "mp4a"],
        "mp4a" => vec!["mp3", "wav", "aac", "flac", "ogg", "m4a"],
        _ => vec![],
    }
}

fn get_default_target(filename: &str) -> Option<&'static str> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "pdf" => Some("docx"),
        "docx" | "doc" | "pptx" | "ppt" | "txt" | "md" => Some("pdf"),
        "png" | "bmp" | "tiff" => Some("jpg"),
        "jpg" | "jpeg" | "webp" | "ico" | "gif" => Some("png"),
        "csv" => Some("xlsx"),
        "json" => Some("csv"),
        "mp4" | "mkv" | "mov" | "avi" | "webm" => Some("mp3"),
        "mp3" => Some("wav"),
        "wav" | "aac" | "flac" | "ogg" | "m4a" | "mp4a" => Some("mp3"),
        _ => None,
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "Local".to_string();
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

fn format_storage_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes < 1024u64 * 1024 * 1024 * 1024 {
        let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        if gb >= 100.0 {
            format!("{gb:.0} GB")
        } else {
            format!("{gb:.1} GB")
        }
    } else {
        format!("{:.2} TB", bytes as f64 / (1024.0 * 1024.0 * 1024.0 * 1024.0))
    }
}

#[component]
pub fn Home() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let mut recent_files = use_signal(Vec::<RecentEntry>::new);
    let mut media_total = use_signal(|| 0usize);
    let mut note_total = use_signal(|| 0usize);
    let mut storage_total = use_signal(|| 0u64);
    let mut storage_free = use_signal(|| 0u64);
    let mut storage_used = use_signal(|| 0u64);
    let mut workspace_root = use_signal(String::new);
    let mut video_count = use_signal(|| 0usize);
    let mut video_bytes = use_signal(|| 0u64);
    let mut audio_count = use_signal(|| 0usize);
    let mut audio_bytes = use_signal(|| 0u64);
    let mut image_count = use_signal(|| 0usize);
    let mut image_bytes = use_signal(|| 0u64);
    let mut document_count = use_signal(|| 0usize);
    let mut document_bytes = use_signal(|| 0u64);
    let mut converted_count = use_signal(|| 0usize);
    let mut converted_bytes = use_signal(|| 0u64);

    // Quick File Convert state
    let mut quick_file = use_signal(|| None::<FileData>);
    let mut quick_name = use_signal(String::new);
    let mut quick_target = use_signal(|| None::<String>);
    let mut quick_dragging = use_signal(|| false);
    let mut quick_converting = use_signal(|| false);
    let mut quick_result = use_signal(|| None::<(String, String)>);

    use_effect(move || {
        spawn(async move {
            let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.heroSequence();");
        });
    });

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            let mut merged: Vec<RecentEntry> = Vec::new();
            if let Ok(roots) = api.fs_roots().await {
                workspace_root.set(roots.default_path.clone());
                let ws = roots.default_path.to_lowercase();
                let chosen = roots
                    .roots
                    .iter()
                    .filter(|r| r.kind == "drive" && r.total_bytes.unwrap_or(0) > 0)
                    .filter(|r| ws.starts_with(&r.path.to_lowercase()))
                    .max_by_key(|r| r.path.len())
                    .or_else(|| {
                        roots
                            .roots
                            .iter()
                            .find(|r| r.kind == "drive" && r.total_bytes.unwrap_or(0) > 0)
                    });
                if let Some(root) = chosen {
                    let total = root.total_bytes.unwrap_or(0);
                    let free = root.free_bytes.unwrap_or(0).min(total);
                    storage_total.set(total);
                    storage_free.set(free);
                    storage_used.set(total.saturating_sub(free));
                }
            }
            if let Ok(conv) = api.list_converted().await {
                converted_count.set(conv.files.len());
                converted_bytes.set(conv.files.iter().map(|f| f.size).sum());
                for f in conv.files.into_iter().take(4) {
                    let ext = f.filename.rsplit('.').next().unwrap_or("FILE").to_uppercase();
                    merged.push(RecentEntry {
                        name: f.filename,
                        kind: "converted",
                        ext,
                        size: f.size,
                    });
                }
            }
            if let Ok(list) = api.list_media().await {
                media_total.set(list.video.len() + list.audio.len() + list.image.len());
                for m in list.video.into_iter().chain(list.audio).chain(list.image).take(4) {
                    let ext = m.name.rsplit('.').next().unwrap_or("MEDIA").to_uppercase();
                    merged.push(RecentEntry {
                        name: m.name,
                        kind: "media",
                        ext,
                        size: m.size,
                    });
                }
            }
            if let Ok(counts) = api.fs_category_counts().await {
                image_count.set(counts.image.count);
                image_bytes.set(counts.image.bytes);
                video_count.set(counts.video.count);
                video_bytes.set(counts.video.bytes);
                audio_count.set(counts.audio.count);
                audio_bytes.set(counts.audio.bytes);
                document_count.set(counts.document.count);
                document_bytes.set(counts.document.bytes);
            }
            if let Ok(items) = api.list_vault().await {
                note_total.set(count_notes(&items));
            }
            merged.truncate(5);
            recent_files.set(merged);
        });
    });

    let current_quick_name = quick_name.read().clone();
    let available_targets = get_available_targets(&current_quick_name);
    let total_disk = storage_total();
    let free_disk = storage_free();
    let used_disk = storage_used();
    let has_disk = total_disk > 0;
    let storage_pct = if has_disk {
        ((used_disk as f64 / total_disk as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let workspace_path = workspace_root();
    let workspace_display_path = friendly_storage_path(&workspace_path);
    let device_file_total = image_count() + video_count() + audio_count() + document_count();

    rsx! {
        div { class: "home-dashboard",
            // Hero Welcome Banner (Concept A & Concept B)
            section { class: "welcome-hero",
                div { class: "welcome-hero-copy",
                    h1 { "Welcome to FastMojo" }
                    p { "A smarter way to manage your media, file & PDF studio, and local knowledge vault — 100% private and offline." }
                }
                div { class: "welcome-hero-art",
                    Logo { compact: false }
                }
            }

            // Storage Overview
            section { class: "home-section home-storage-section",
                div { class: "home-section-head",
                    h2 { "Storage" }
                    Link { class: "view-all-link", to: Route::Settings {},
                        span { "Manage" }
                        Icon { kind: IconKind::ChevronRight, size: 14 }
                    }
                }

                div { class: "home-storage-card",
                    div { class: "home-storage-card-head",
                        div { class: "home-storage-title",
                            span { class: "home-storage-eyebrow", "All files" }
                            if !workspace_display_path.is_empty() {
                                span { class: "home-storage-path", title: "{workspace_display_path}", "{workspace_display_path}" }
                            }
                        }
                        span { class: "home-storage-pct",
                            if has_disk { "{storage_pct:.0}% used" } else { "Unavailable" }
                        }
                    }
                    div { class: "home-storage-usage",
                        strong { class: "home-storage-used",
                            if has_disk { "{format_storage_bytes(used_disk)}" } else { "—" }
                        }
                        span { class: "home-storage-divider", "|" }
                        span { class: "home-storage-total",
                            if has_disk { "{format_storage_bytes(total_disk)}" } else { "—" }
                        }
                    }
                    div { class: "home-storage-bar",
                        div { class: "home-storage-bar-fill", style: "width: {storage_pct:.1}%;" }
                    }
                    div { class: "home-storage-meta",
                        span {
                            if has_disk { "{format_storage_bytes(free_disk)} free" } else { "Storage details unavailable" }
                        }
                        span { "{device_file_total} files on device · {converted_count()} converted · {note_total()} notes" }
                    }
                }

                div { class: "home-storage-tiles",
                    Link { class: "home-storage-tile", to: Route::Media {},
                        span { class: "home-storage-tile-icon blue",
                            Icon { kind: IconKind::Image, size: 28 }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Photos" }
                            span { "{image_count()} · {format_storage_bytes(image_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Media {},
                        span { class: "home-storage-tile-icon violet",
                            Icon { kind: IconKind::Video, size: 28 }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Videos" }
                            span { "{video_count()} · {format_storage_bytes(video_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Files {},
                        span { class: "home-storage-tile-icon rose",
                            Icon { kind: IconKind::File, size: 28 }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Documents" }
                            span { "{document_count()} · {format_storage_bytes(document_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Media {},
                        span { class: "home-storage-tile-icon amber",
                            Icon { kind: IconKind::Music, size: 28 }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Audio" }
                            span { "{audio_count()} · {format_storage_bytes(audio_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Convert {},
                        span { class: "home-storage-tile-icon emerald",
                            Icon { kind: IconKind::Convert, size: 28 }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Converted" }
                            span { "{converted_count()} · {format_storage_bytes(converted_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Vault {},
                        span { class: "home-storage-tile-icon primary",
                            Icon { kind: IconKind::Vault, size: 28 }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Notes" }
                            span { "{note_total()} notes" }
                        }
                    }
                }
            }

            // 4-Column Quick Actions Grid
            section { class: "home-section",
                div { class: "home-section-head",
                    h2 { "Quick Actions" }
                }
                div { class: "quick-actions-grid",
                    Link { class: "quick-action-card", to: Route::Media {},
                        div { class: "qa-icon-circle primary",
                            Icon { kind: IconKind::Play, size: 18 }
                        }
                        strong { "Play Media" }
                        span { "{media_total()} local & server files" }
                    }
                    Link { class: "quick-action-card", to: Route::Convert {},
                        div { class: "qa-icon-circle",
                            Icon { kind: IconKind::Convert, size: 18 }
                        }
                        strong { "Convert & PDF" }
                        span { "Convert, scan, sign & OCR" }
                    }
                    Link { class: "quick-action-card", to: Route::Vault {},
                        div { class: "qa-icon-circle",
                            Icon { kind: IconKind::Vault, size: 18 }
                        }
                        strong { "Open Vault" }
                        span { "{note_total()} Markdown notes" }
                    }
                    Link {
                        class: "quick-action-card",
                        to: Route::Files {},
                        div { class: "qa-icon-circle",
                            Icon { kind: IconKind::Folder, size: 18 }
                        }
                        strong { "File Manager" }
                        span { "Browse files, drives & transfer" }
                    }
                    Link { class: "quick-action-card", to: Route::Settings {},
                        div { class: "qa-icon-circle",
                            Icon { kind: IconKind::Server, size: 18 }
                        }
                        strong { "Sync Server" }
                        span { "CasaOS, NAS & settings" }
                    }
                }
            }

            // Bottom Split: Recent Files + Instant Quick Convert
            div { class: "home-bottom-grid",
                // Recent Files
                section { class: "home-section",
                    div { class: "home-section-head",
                        h2 { "Recent Files" }
                        Link { class: "view-all-link", to: Route::Media {},
                            span { "View all" }
                            Icon { kind: IconKind::ChevronRight, size: 14 }
                        }
                    }

                    if recent_files.read().is_empty() {
                        div { class: "empty-panel",
                            Icon { kind: IconKind::File, size: 32 }
                            p { "No recent media or converted outputs yet. Upload media or convert a file to see activity here." }
                        }
                    } else {
                        div { class: "recent-files-list",
                            for entry in recent_files.read().iter() {
                                {
                                    let is_media = entry.kind == "media";
                                    let size_lbl = format_bytes(entry.size);
                                    let dl_url = api.convert_download_url(&entry.name);
                                    let kind_lbl = if is_media { "Media Library" } else { "Converted Output" };
                                    rsx! {
                                        div { key: "{entry.kind}_{entry.name}", class: "recent-file-row",
                                            span {
                                                class: if is_media { "recent-file-badge media" } else { "recent-file-badge" },
                                                "{entry.ext}"
                                            }
                                            div { class: "recent-file-meta",
                                                span { class: "recent-file-name", title: "{entry.name}", "{entry.name}" }
                                                span { class: "recent-file-sub", "{size_lbl} · {kind_lbl}" }
                                            }
                                            if is_media {
                                                Link {
                                                    class: "icon-button sm",
                                                    to: Route::Media {},
                                                    title: "Open in Media Library",
                                                    Icon { kind: IconKind::Play, size: 14 }
                                                }
                                            } else {
                                                a {
                                                    class: "icon-button sm",
                                                    href: "{dl_url}",
                                                    download: "{entry.name}",
                                                    title: "Download converted output",
                                                    Icon { kind: IconKind::Download, size: 14 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Instant Quick Convert Card
                section { class: "home-quick-convert-card",
                    div { class: "quick-convert-header",
                        div {
                            h2 { "Quick File Convert" }
                            p { "Drop any document, image, or media for instant conversion." }
                        }
                        Link { class: "view-all-link", to: Route::Convert {},
                            span { "PDF Studio" }
                            Icon { kind: IconKind::ChevronRight, size: 14 }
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
                                    Icon { kind: IconKind::Download, size: 30 }
                                    div { class: "quick-drop-prompt",
                                        strong { "Drop a file or click to convert" }
                                        span { "PDF, DOCX, PNG, MP4, MKV, MP3, XLSX" }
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
                                        span { class: "filee-ready-hint", "Ready — pick output format" }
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
                                    "Clear"
                                }
                            }

                            div { class: "filee-target-section",
                                div { class: "target-label-row",
                                    strong { "Target Format" }
                                    if let Some(target) = quick_target.read().as_ref() {
                                        span { class: "active-target-hint", "{target.to_uppercase()}" }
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
                                                        toast.success(format!("Converted: {name}"));
                                                        if let Ok(conv) = api.list_converted().await {
                                                            let mut refreshed: Vec<RecentEntry> = conv.files.into_iter().take(5).map(|cf| {
                                                                let ext = cf.filename.rsplit('.').next().unwrap_or("FILE").to_uppercase();
                                                                RecentEntry { name: cf.filename, kind: "converted", ext, size: cf.size }
                                                            }).collect();
                                                            refreshed.truncate(5);
                                                            recent_files.set(refreshed);
                                                        }
                                                    }
                                                    Ok(resp) => toast.error(resp.error.unwrap_or_else(|| "Conversion failed".to_string())),
                                                    Err(err) => toast.error(err),
                                                }
                                            });
                                        }
                                    },
                                    if quick_converting() {
                                        Icon { kind: IconKind::Refresh, size: 16 }
                                        span { "Converting…" }
                                    } else if let Some(target) = quick_target.read().as_ref() {
                                        Icon { kind: IconKind::Convert, size: 16 }
                                        span { "Convert to {target.to_uppercase()}" }
                                    } else {
                                        Icon { kind: IconKind::Convert, size: 16 }
                                        span { "Select Target" }
                                    }
                                }
                            }

                            if let Some((filename, direction)) = quick_result.read().clone() {
                                {
                                    let dl_url = api.convert_download_url(&filename);
                                    rsx! {
                                        div { class: "alert-banner success",
                                            Icon { kind: IconKind::Check, size: 18 }
                                            div { class: "alert-content",
                                                strong { "{direction}" }
                                                p { "{filename}" }
                                            }
                                            a {
                                                class: "btn-primary sm",
                                                href: "{dl_url}",
                                                download: "{filename}",
                                                Icon { kind: IconKind::Download, size: 14 }
                                                span { "Download" }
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

fn count_notes(items: &[crate::api::VaultItem]) -> usize {
    items.iter().fold(0, |acc, item| {
        let self_count = usize::from(item.item_type == "file");
        let child_count = item.children.as_deref().map(count_notes).unwrap_or(0);
        acc + self_count + child_count
    })
}
