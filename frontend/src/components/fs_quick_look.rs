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
        return "-".to_string();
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

fn office_mime(ext: &str) -> &'static str {
    match ext {
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "rtf" => "application/rtf",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        _ => "*/*",
    }
}

fn parse_delimited_rows(content: &str, delim: char, max_rows: usize) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for line in content.lines().take(max_rows) {
        let mut row = Vec::new();
        let mut cur = String::new();
        let mut in_quotes = false;
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '"' {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            } else if ch == delim && !in_quotes {
                row.push(cur.trim().to_string());
                cur.clear();
            } else {
                cur.push(ch);
            }
        }
        row.push(cur.trim().to_string());
        rows.push(row);
    }
    rows
}

fn open_external_native_js(path: &str, mime: &str) -> String {
    let path_json = serde_json::to_string(path).unwrap_or_else(|_| "\"\"".to_string());
    let mime_json = serde_json::to_string(mime).unwrap_or_else(|_| "\"*/*\"".to_string());
    format!(
        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'open_external_file', path: {path_json}, mime: {mime_json} }})); }}"
    )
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
    let mut pdf_bytes = use_signal(Vec::<u8>::new);
    let mut pdf_page = use_signal(|| 1usize);
    let mut pdf_page_count = use_signal(|| 0usize);
    let mut pdf_page_loading = use_signal(|| false);
    let mut pdf_zoom = use_signal(|| 1.0_f64);
    let mut pdf_fullscreen = use_signal(|| true);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let mut media_busy = use_signal(|| false);

    let kind = entry.kind.clone();
    let is_pdf = kind == "pdf";
    let ext = entry.ext.to_lowercase();
    let is_markdown = ext == "md" || ext == "markdown";
    let is_csv = ext == "csv" || ext == "tsv";
    let is_office = matches!(
        ext.as_str(),
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "rtf"
    );
    let csv_delim = if ext == "tsv" { '\t' } else { ',' };
    let ext_mime = office_mime(&ext).to_string();
    let raw_url = api.fs_raw_url(&entry.path);

    let api_effect = api.clone();
    let effect_name = entry.name.clone();
    let effect_path = entry.path.clone();
    let effect_kind = entry.kind.clone();
    let effect_is_csv = is_csv;

    use_effect(move || {
        let path = effect_path.clone();
        let name = effect_name.clone();
        let kind = effect_kind.clone();
        text_res.set(None);
        pdf_img.set(String::new());
        pdf_bytes.set(Vec::new());
        pdf_page.set(1);
        pdf_page_count.set(0);
        pdf_page_loading.set(false);
        pdf_zoom.set(1.0);
        pdf_fullscreen.set(true);
        error.set(None);
        loading.set(false);

        if kind == "text" || effect_is_csv {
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
                    Ok(bytes) => {
                        pdf_bytes.set(bytes.clone());
                        match api.pdf_render_page(&name, bytes, 1, 1.6, "", &[]).await {
                            Ok(res) if res.success && !res.image.is_empty() => {
                                pdf_img.set(res.image);
                                pdf_page.set(res.page.max(1));
                                pdf_page_count.set(res.page_count.max(1));
                            }
                            Ok(res) => error.set(Some(
                                res.error
                                    .unwrap_or_else(|| "Could not render the PDF preview".to_string()),
                            )),
                            Err(err) => error.set(Some(err)),
                        }
                    }
                    Err(err) => error.set(Some(err)),
                }
                loading.set(false);
            });
        }
    });

    let go_pdf_page = {
        let api = api.clone();
        let name = entry.name.clone();
        Callback::new(move |page: usize| {
            let bytes = pdf_bytes.read().clone();
            if bytes.is_empty() {
                return;
            }
            let total = pdf_page_count().max(1);
            let page = page.clamp(1, total);
            let api = api.clone();
            let name = name.clone();
            pdf_page.set(page);
            pdf_page_loading.set(true);
            error.set(None);
            spawn(async move {
                match api.pdf_render_page(&name, bytes, page, 1.6, "", &[]).await {
                    Ok(res) if res.success && !res.image.is_empty() => {
                        pdf_img.set(res.image);
                        if res.page_count > 0 {
                            pdf_page_count.set(res.page_count);
                        }
                    }
                    Ok(res) => error.set(Some(
                        res.error
                            .unwrap_or_else(|| format!("Could not render page {page}")),
                    )),
                    Err(err) => error.set(Some(err)),
                }
                pdf_page_loading.set(false);
            });
        })
    };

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
    let path_for_ext_body = entry.path.clone();
    let path_for_ext_footer = entry.path.clone();
    let mime_for_ext_body = ext_mime.clone();
    let mime_for_ext_footer = ext_mime.clone();
    let api_media = api.clone();

    let pdf_img_now = pdf_img.read().clone();
    let pdf_error_now = error.read().clone();
    let cur_pdf_page = pdf_page().clamp(1, pdf_page_count().max(1));
    let total_pdf_pages = pdf_page_count().max(1);
    let zoom_pct = (pdf_zoom() * 100.0).round() as i32;
    let pdf_zoom_style = if (pdf_zoom() - 1.0).abs() < 0.01 {
        "max-width: 100%; max-height: 100%; width: auto; height: auto;".to_string()
    } else {
        format!(
            "width: {:.0}%; max-width: none; max-height: none; height: auto;",
            pdf_zoom() * 100.0
        )
    };
    let pdf_fullscreen_now = pdf_fullscreen();
    let dialog_class = if is_pdf {
        if pdf_fullscreen_now {
            "fs-quicklook-dialog is-pdf is-pdf-fullscreen"
        } else {
            "fs-quicklook-dialog is-pdf"
        }
    } else {
        "fs-quicklook-dialog"
    };
    let backdrop_class = if is_pdf && pdf_fullscreen_now {
        "modal-backdrop fs-quicklook-backdrop is-pdf-fullscreen-backdrop"
    } else {
        "modal-backdrop fs-quicklook-backdrop"
    };

    rsx! {
        div {
            class: "{backdrop_class}",
            onclick: move |_| on_close.call(()),
            div {
                class: "{dialog_class}",
                tabindex: "0",
                onclick: move |e| e.stop_propagation(),
                onmounted: move |e| {
                    spawn(async move {
                        let _ = e.set_focus(true).await;
                    });
                },
                onkeydown: {
                    let go_pdf = go_pdf_page.clone();
                    move |e| {
                        if e.key() == Key::Escape {
                            e.stop_propagation();
                            on_close.call(());
                        } else if is_pdf && e.key() == Key::ArrowLeft {
                            if cur_pdf_page > 1 {
                                e.stop_propagation();
                                go_pdf.call(cur_pdf_page - 1);
                            }
                        } else if is_pdf && e.key() == Key::ArrowRight {
                            if cur_pdf_page < total_pdf_pages {
                                e.stop_propagation();
                                go_pdf.call(cur_pdf_page + 1);
                            }
                        }
                    }
                },
                div { class: "fs-quicklook-header",
                    div { class: "fs-quicklook-title",
                        Icon { kind: kind_icon(&kind, entry.is_dir), size: 18 }
                        span { class: "fs-quicklook-name", "{entry.name}" }
                        if is_pdf {
                            span { class: "fs-quicklook-pdf-badge", "PDF fullscreen viewer" }
                        }
                    }
                    div { class: "fs-quicklook-header-actions",
                        if is_pdf {
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                title: if pdf_fullscreen_now { "Exit fullscreen" } else { "Fullscreen" },
                                aria_label: if pdf_fullscreen_now { "Exit fullscreen" } else { "Fullscreen" },
                                onclick: move |_| pdf_fullscreen.set(!pdf_fullscreen()),
                                Icon {
                                    kind: if pdf_fullscreen_now { IconKind::Minimize } else { IconKind::Maximize },
                                    size: 16
                                }
                            }
                        }
                        button {
                            class: "icon-button sm",
                            r#type: "button",
                            title: "Close (Esc)",
                            aria_label: "Close preview",
                            onclick: move |_| on_close.call(()),
                            Icon { kind: IconKind::Close, size: 16 }
                        }
                    }
                }
                div { class: if is_pdf { "fs-quicklook-body is-pdf" } else { "fs-quicklook-body" },
                    if is_pdf {
                        div { class: "fs-quicklook-pdf-wrap",
                            div { class: "fs-quicklook-pdf-toolbar",
                                div { class: "fs-quicklook-pdf-pager",
                                    button {
                                        class: "icon-button sm",
                                        r#type: "button",
                                        title: "Previous page (Left arrow)",
                                        aria_label: "Previous page",
                                        disabled: loading() || pdf_page_loading() || cur_pdf_page <= 1,
                                        onclick: {
                                            let go = go_pdf_page.clone();
                                            move |_| go.call(cur_pdf_page.saturating_sub(1).max(1))
                                        },
                                        Icon { kind: IconKind::ChevronLeft, size: 16 }
                                    }
                                    span { class: "fs-quicklook-pdf-count", "Page {cur_pdf_page} / {total_pdf_pages}" }
                                    button {
                                        class: "icon-button sm",
                                        r#type: "button",
                                        title: "Next page (Right arrow)",
                                        aria_label: "Next page",
                                        disabled: loading() || pdf_page_loading() || cur_pdf_page >= total_pdf_pages,
                                        onclick: {
                                            let go = go_pdf_page.clone();
                                            move |_| go.call((cur_pdf_page + 1).min(total_pdf_pages))
                                        },
                                        Icon { kind: IconKind::ChevronRight, size: 16 }
                                    }
                                }
                                div { class: "fs-quicklook-pdf-zoom",
                                    button {
                                        class: "icon-button sm",
                                        r#type: "button",
                                        title: "Zoom out",
                                        aria_label: "Zoom out",
                                        disabled: pdf_zoom() <= 0.75,
                                        onclick: move |_| pdf_zoom.set((pdf_zoom() - 0.25).max(0.75)),
                                        Icon { kind: IconKind::ZoomOut, size: 15 }
                                    }
                                    span { class: "fs-quicklook-pdf-zoom-val", "{zoom_pct}%" }
                                    button {
                                        class: "icon-button sm",
                                        r#type: "button",
                                        title: "Zoom in",
                                        aria_label: "Zoom in",
                                        disabled: pdf_zoom() >= 3.0,
                                        onclick: move |_| pdf_zoom.set((pdf_zoom() + 0.25).min(3.0)),
                                        Icon { kind: IconKind::ZoomIn, size: 15 }
                                    }
                                    button {
                                        class: "fs-quicklook-pdf-fit-btn",
                                        r#type: "button",
                                        title: "Fit page",
                                        onclick: move |_| pdf_zoom.set(1.0),
                                        "Fit"
                                    }
                                }
                            }
                            div { class: "fs-quicklook-pdf-stage",
                                if loading() && pdf_img_now.is_empty() {
                                    div { class: "fs-quicklook-loading", "Loading PDF preview." }
                                } else if let Some(err) = pdf_error_now {
                                    div { class: "fs-quicklook-error",
                                        Icon { kind: IconKind::Alert, size: 24 }
                                        p { "{err}" }
                                    }
                                } else if pdf_page_loading() {
                                    div { class: "fs-quicklook-loading", "Rendering page {cur_pdf_page}." }
                                } else if !pdf_img_now.is_empty() {
                                    img {
                                        class: "fs-quicklook-pdf-page",
                                        src: "{pdf_img_now}",
                                        alt: "{entry.name} - page {cur_pdf_page}",
                                        style: "{pdf_zoom_style}",
                                        draggable: "false",
                                    }
                                } else {
                                    div { class: "fs-quicklook-loading", "No page preview available." }
                                }
                            }
                        }
                    } else if entry.is_dir {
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
                        div { class: "fs-quicklook-loading", "Loading preview." }
                    } else if let Some(err) = error() {
                        div { class: "fs-quicklook-error",
                            Icon { kind: IconKind::Alert, size: 24 }
                            p { "{err}" }
                        }
                    } else if is_csv {
                        if let Some(res) = text_res() {
                            if res.binary {
                                div { class: "fs-quicklook-folder",
                                    Icon { kind: IconKind::File, size: 40 }
                                    p { "Binary file - no table preview available." }
                                }
                            } else {
                                {
                                    let rows = parse_delimited_rows(&res.content, csv_delim, 200);
                                    let headers = rows.first().cloned().unwrap_or_default();
                                    let body_rows = if rows.len() > 1 { rows[1..].to_vec() } else { Vec::new() };
                                    rsx! {
                                        div { class: "fs-quicklook-text-wrap fs-quicklook-csv-wrap",
                                            if res.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview truncated to the first 256 KB / 200 rows." }
                                            }
                                            table { class: "fs-quicklook-csv-table",
                                                if !headers.is_empty() {
                                                    thead {
                                                        tr {
                                                            for (ci, h) in headers.iter().enumerate() {
                                                                th { key: "csvh-{ci}", "{h}" }
                                                            }
                                                        }
                                                    }
                                                }
                                                tbody {
                                                    for (ri, row) in body_rows.iter().enumerate() {
                                                        tr { key: "csvr-{ri}",
                                                            for (ci, cell) in row.iter().enumerate() {
                                                                td { key: "csvc-{ri}-{ci}", "{cell}" }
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
                    } else if is_office {
                        div { class: "fs-quicklook-folder",
                            Icon { kind: IconKind::File, size: 48 }
                            p { "Open this document in your installed Office / viewer app." }
                            div { style: "display: flex; gap: 10px; flex-wrap: wrap; justify-content: center;",
                                button {
                                    class: "btn-primary",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let js = open_external_native_js(&path_for_ext_body, &mime_for_ext_body);
                                        spawn(async move {
                                            let _ = document::eval(&js).await;
                                        });
                                    },
                                    Icon { kind: IconKind::Share, size: 16 }
                                    span { "Open with app" }
                                }
                                a {
                                    class: "btn-secondary",
                                    href: "{raw_url}",
                                    download: "{entry.name}",
                                    Icon { kind: IconKind::Download, size: 16 }
                                    span { "Download" }
                                }
                            }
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
                            "text" => rsx! {
                                if let Some(res) = text_res() {
                                    if res.binary {
                                        div { class: "fs-quicklook-folder",
                                            Icon { kind: IconKind::File, size: 40 }
                                            p { "Binary file - no text preview available." }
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
                        span { " - " }
                        span { "Modified {modified_label}" }
                        if entry.is_symlink {
                            span { " - Symlink" }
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
                        if is_office || is_csv {
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                onclick: move |_| {
                                    let js = open_external_native_js(&path_for_ext_footer, &mime_for_ext_footer);
                                    spawn(async move {
                                        let _ = document::eval(&js).await;
                                    });
                                },
                                Icon { kind: IconKind::Share, size: 15 }
                                span { "Open with app" }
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
