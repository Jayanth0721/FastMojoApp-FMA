//! Quick Look overlay (Space) for the File Manager explorer.
//!
//! Reuses the existing media stream, PDF renderer, image preview and safe Markdown renderer.

use dioxus::prelude::*;

use crate::api::types::{FsEntry, FsTextResponse};
use crate::api::use_api_client;
use crate::app::{HandoffState, Route};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::render_safe_markdown;

fn format_bytes(bytes: u64) -> String {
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

fn format_modified(ms: u64) -> String {
    if ms == 0 {
        return "—".to_string();
    }
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m) = (rem / 3600, (rem % 3600) / 60);
    // Civil date from days since Unix epoch (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if mo <= 2 { y + 1 } else { y };
    format!("{year:04}-{mo:02}-{d:02} {h:02}:{m:02}")
}

fn kind_icon(kind: &str, is_dir: bool) -> IconKind {
    if is_dir {
        return IconKind::Folder;
    }
    match kind {
        "image" => IconKind::Image,
        "video" => IconKind::Media,
        "audio" => IconKind::Music,
        "archive" => IconKind::Archive,
        "text" => IconKind::Edit,
        _ => IconKind::File,
    }
}

#[component]
pub fn FsQuickLook(
    entry: FsEntry,
    on_close: EventHandler<()>,
    on_open: EventHandler<FsEntry>,
) -> Element {
    let api = use_api_client();
    let mut handoff = use_context::<HandoffState>();
    let nav = use_navigator();
    let mut toast = use_toast();

    let mut text_res = use_signal(|| Option::<FsTextResponse>::None);
    let mut pdf_img = use_signal(String::new);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let mut media_busy = use_signal(|| false);

    let kind = entry.kind.clone();
    let ext = entry.ext.to_lowercase();
    let is_markdown = ext == "md" || ext == "markdown";
    let raw_url = api.fs_raw_url(&entry.path);
    let entry_for_effect = entry.clone();
    let api_effect = api.clone();

    use_effect(move || {
        let path = entry_for_effect.path.clone();
        let name = entry_for_effect.name.clone();
        let kind = entry_for_effect.kind.clone();
        text_res.set(None);
        pdf_img.set(String::new());
        error.set(None);
        loading.set(false);

        if kind == "text" {
            loading.set(true);
            let api = api_effect.clone();
            spawn(async move {
                match api.fs_text(&path, 256 * 1024).await {
                    Ok(res) => text_res.set(Some(res)),
                    Err(err) => error.set(Some(err)),
                }
                loading.set(false);
            });
        } else if kind == "pdf" {
            loading.set(true);
            let api = api_effect.clone();
            spawn(async move {
                match api.fs_fetch_bytes(&path).await {
                    Ok(bytes) => match api.pdf_render_page(&name, bytes, 1, 1.0, "").await {
                        Ok(res) if res.success && !res.image.is_empty() => pdf_img.set(res.image),
                        Ok(res) => error.set(Some(
                            res.error
                                .unwrap_or_else(|| "Could not render the first PDF page".to_string()),
                        )),
                        Err(err) => error.set(Some(err)),
                    },
                    Err(err) => error.set(Some(err)),
                }
                loading.set(false);
            });
        }
    });

    let size_label = if entry.is_dir {
        "Folder".to_string()
    } else {
        format_bytes(entry.size)
    };
    let modified_label = format_modified(entry.modified_ms);
    let can_open_media = matches!(kind.as_str(), "video" | "audio");
    let open_folder = entry.is_dir;
    let entry_for_media = entry.clone();
    let entry_for_folder = entry.clone();
    let entry_for_folder_footer = entry.clone();
    let api_media = api.clone();

    rsx! {
        div {
            class: "modal-backdrop fs-quicklook-backdrop",
            onclick: move |_| on_close.call(()),
            div {
                class: "fs-quicklook-dialog",
                tabindex: "0",
                onclick: move |e| e.stop_propagation(),
                onmounted: move |e| {
                    spawn(async move {
                        let _ = e.set_focus(true).await;
                    });
                },
                onkeydown: move |e| {
                    if e.key() == Key::Escape {
                        e.stop_propagation();
                        on_close.call(());
                    }
                },
                div { class: "fs-quicklook-header",
                    div { class: "fs-quicklook-title",
                        Icon { kind: kind_icon(&kind, entry.is_dir), size: 18 }
                        span { class: "fs-quicklook-name", "{entry.name}" }
                    }
                    button {
                        class: "icon-button sm",
                        r#type: "button",
                        title: "Close (Esc)",
                        onclick: move |_| on_close.call(()),
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }
                div { class: "fs-quicklook-body",
                    if entry.is_dir {
                        div { class: "fs-quicklook-folder",
                            Icon { kind: IconKind::Folder, size: 56 }
                            p { "Folder preview" }
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                onclick: move |_| {
                                    on_open.call(entry_for_folder.clone());
                                },
                                "Open folder"
                            }
                        }
                    } else if loading() {
                        div { class: "fs-quicklook-loading", "Loading preview…" }
                    } else if let Some(err) = error() {
                        div { class: "fs-quicklook-error",
                            Icon { kind: IconKind::Alert, size: 24 }
                            p { "{err}" }
                        }
                    } else {
                        match kind.as_str() {
                            "image" => rsx! {
                                div { class: "fs-quicklook-media",
                                    img {
                                        class: "fs-quicklook-image",
                                        src: "{raw_url}",
                                        alt: "{entry.name}",
                                    }
                                }
                            },
                            "video" => rsx! {
                                div { class: "fs-quicklook-media",
                                    video {
                                        class: "fs-quicklook-video",
                                        src: "{raw_url}",
                                        controls: true,
                                        preload: "metadata",
                                    }
                                }
                            },
                            "audio" => rsx! {
                                div { class: "fs-quicklook-media fs-quicklook-audio",
                                    Icon { kind: IconKind::Music, size: 48 }
                                    audio {
                                        class: "fs-quicklook-audio-player",
                                        src: "{raw_url}",
                                        controls: true,
                                        preload: "metadata",
                                    }
                                }
                            },
                            "pdf" => rsx! {
                                div { class: "fs-quicklook-media fs-quicklook-pdf",
                                    if !pdf_img.read().is_empty() {
                                        img {
                                            class: "fs-quicklook-pdf-page",
                                            src: "{pdf_img}",
                                            alt: "{entry.name}",
                                        }
                                    }
                                }
                            },
                            "text" => rsx! {
                                if let Some(res) = text_res() {
                                    if res.binary {
                                        div { class: "fs-quicklook-folder",
                                            Icon { kind: IconKind::File, size: 40 }
                                            p { "Binary file — no text preview available." }
                                        }
                                    } else if is_markdown {
                                        div { class: "fs-quicklook-text-wrap",
                                            if res.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview truncated to the first 256 KB." }
                                            }
                                            div {
                                                class: "fs-quicklook-markdown",
                                                dangerous_inner_html: "{render_safe_markdown(&res.content)}",
                                            }
                                        }
                                    } else {
                                        div { class: "fs-quicklook-text-wrap",
                                            if res.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview truncated to the first 256 KB." }
                                            }
                                            pre { class: "fs-quicklook-text", "{res.content}" }
                                        }
                                    }
                                }
                            },
                            _ => rsx! {
                                div { class: "fs-quicklook-folder",
                                    Icon { kind: kind_icon(&kind, false), size: 48 }
                                    p { "No inline preview for this file type." }
                                    a {
                                        class: "btn-secondary",
                                        href: "{raw_url}",
                                        download: "{entry.name}",
                                        Icon { kind: IconKind::Download, size: 16 }
                                        span { "Download" }
                                    }
                                }
                            },
                        }
                    }
                }
                div { class: "fs-quicklook-footer",
                    div { class: "fs-quicklook-meta",
                        span { "{size_label}" }
                        span { " · " }
                        span { "Modified {modified_label}" }
                        if entry.is_symlink {
                            span { " · Symlink" }
                        }
                    }
                    div { class: "fs-quicklook-actions",
                        if can_open_media {
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                disabled: media_busy(),
                                onclick: move |_| {
                                    let api = api_media.clone();
                                    let path = entry_for_media.path.clone();
                                    media_busy.set(true);
                                    spawn(async move {
                                        match api.fs_open_local_media(&path).await {
                                            Ok(resp) if resp.success => {
                                                if let Some(item) = resp.item {
                                                    handoff.pending.write().open_local_item_id = Some(item.id);
                                                    nav.push(Route::Media {});
                                                }
                                            }
                                            Ok(_) => toast.error("This file cannot be opened in the Media Player"),
                                            Err(err) => toast.error(err),
                                        }
                                        media_busy.set(false);
                                    });
                                },
                                Icon { kind: IconKind::Play, size: 15 }
                                span { "Open in Media Player" }
                            }
                        }
                        if open_folder {
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                onclick: move |_| {
                                    on_open.call(entry_for_folder_footer.clone());
                                },
                                "Open folder"
                            }
                        }
                        a {
                            class: "btn-secondary",
                            href: "{raw_url}",
                            download: "{entry.name}",
                            Icon { kind: IconKind::Download, size: 15 }
                            span { "Download" }
                        }
                    }
                }
            }
        }
    }
}
