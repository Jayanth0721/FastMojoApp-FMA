//! Google Docs / Sheets / Slides / Drive-style full-screen reader & Quick Look overlay.
//! Supports inline viewing for .pdf, .docx, .xlsx, .pptx, .csv, .tsv, .md, .txt, images, video & audio,
//! with a clean 3-dots (`⋮`) overflow menu and Android `Open with app` fallback.

use dioxus::prelude::*;

use crate::api::types::{FsEntry, FsTextResponse, OfficePreviewResponse, VaultItem};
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
        "pdf" => "application/pdf",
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

fn share_external_native_js(path: &str, mime: &str) -> String {
    let path_json = serde_json::to_string(path).unwrap_or_else(|_| "\"\"".to_string());
    let mime_json = serde_json::to_string(mime).unwrap_or_else(|_| "\"*/*\"".to_string());
    format!(
        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'share_external_file', path: {path_json}, mime: {mime_json} }})); }}"
    )
}

fn copy_text_js(text: &str) -> String {
    let json = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    format!("if (navigator.clipboard && navigator.clipboard.writeText) {{ navigator.clipboard.writeText({json}).catch(()=>{{}}); }}")
}

fn reset_viewport_zoom_js() -> &'static str {
    "var m=document.querySelector('meta[name=viewport]'); if(m){var orig=m.getAttribute('content')||'width=device-width, initial-scale=1.0'; m.setAttribute('content','width=device-width, initial-scale=1.0, maximum-scale=1.0'); void document.body.offsetHeight; setTimeout(function(){m.setAttribute('content',orig);},120);}"
}

fn format_badge(ext: &str, kind: &str) -> (&'static str, &'static str) {
    match ext {
        "pdf" => ("PDF", "is-pdf"),
        "docx" | "doc" | "odt" | "rtf" => ("DOC", "is-doc"),
        "xlsx" | "xls" | "ods" | "csv" | "tsv" => ("XLS", "is-xls"),
        "pptx" | "ppt" | "odp" => ("PPT", "is-ppt"),
        "md" | "markdown" => ("MD", "is-txt"),
        "txt" => ("TXT", "is-txt"),
        _ => match kind {
            "pdf" => ("PDF", "is-pdf"),
            "text" => ("TXT", "is-txt"),
            _ => ("FILE", "is-other"),
        },
    }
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

fn ocr_supported_ext(ext: &str) -> bool {
    matches!(
        ext,
        "pdf" | "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "gif"
    )
}

fn sanitize_ocr_stem(name: &str) -> String {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let mut out = String::new();
    let mut last_sep = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
            last_sep = false;
        } else if !last_sep && !out.is_empty() {
            out.push('_');
            last_sep = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| c == '_' || c == '-' || c == '.');
    if trimmed.is_empty() {
        "Document".to_string()
    } else {
        trimmed.to_string()
    }
}

fn collect_vault_note_paths(items: &[VaultItem], out: &mut Vec<String>) {
    for it in items {
        if it.item_type == "file" {
            out.push(it.path.to_lowercase());
        }
        if let Some(children) = &it.children {
            collect_vault_note_paths(children, out);
        }
    }
}

fn ocr_note_markdown(source_name: &str, source_path: &str, text: &str) -> String {
    format!(
        "# OCR: {source_name}\n\n> Extracted offline on-device with Offline OCR from `{source_path}`\n\n---\n\n{text}\n"
    )
}

fn css_font_family(raw: &str) -> String {
    let f = raw.trim().trim_matches('"').trim_matches('\'');
    if f.is_empty() {
        return String::new();
    }
    let low = f.to_ascii_lowercase();
    let fallback = if low.contains("courier") || low.contains("consolas") || low.contains("mono") {
        "\"Liberation Mono\", \"Droid Sans Mono\", monospace"
    } else if low.contains("times") || low.contains("cambria") || low.contains("georgia") || low.contains("garamond") || low.contains("palatino") || low.contains("serif") {
        "\"Caladea\", \"Liberation Serif\", \"Noto Serif\", Georgia, serif"
    } else if low.contains("calibri") {
        "\"Carlito\", \"Roboto\", \"Noto Sans\", sans-serif"
    } else if low.contains("arial") || low.contains("helvetica") {
        "\"Liberation Sans\", \"Roboto\", \"Noto Sans\", Arial, sans-serif"
    } else {
        "\"Roboto\", \"Noto Sans\", sans-serif"
    };
    format!("font-family:'{}',{fallback};", f.replace('\'', ""))
}

fn docx_run_style(run: &crate::api::types::OfficeTextRun, dark: bool) -> String {
    let mut s = css_font_family(&run.font_family);
    if run.font_size > 1.0 {
        let pt = run.font_size * (72.0 / 96.0);
        s.push_str(&format!("font-size:{pt:.1}pt;"));
    }
    if !run.color.is_empty() && !dark {
        s.push_str(&format!("color:{};", run.color));
    }
    if run.bold {
        s.push_str("font-weight:700;");
    }
    if run.italic {
        s.push_str("font-style:italic;");
    }
    if run.underline {
        s.push_str("text-decoration:underline;");
    }
    s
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
    let mut office_res = use_signal(|| Option::<OfficePreviewResponse>::None);
    let mut active_sheet = use_signal(|| 0usize);
    let mut pdf_page_count = use_signal(|| 0usize);
    let mut pdf_show_limit = use_signal(|| 40usize);
    let mut zoom = use_signal(|| 1.0_f64);
    let mut menu_open = use_signal(|| false);
    let mut find_open = use_signal(|| false);
    let mut find_query = use_signal(String::new);
    let mut info_open = use_signal(|| false);
    let mut dark_reader = use_signal(|| false);
    let mut print_layout = use_signal(|| true);
    let mut jump_input = use_signal(String::new);
    let mut slide_cursor = use_signal(|| 1usize);
    let mut slide_touch_start = use_signal(|| Option::<(f64, f64)>::None);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let mut media_busy = use_signal(|| false);
    let mut ocr_busy = use_signal(|| false);
    let mut ocr_error = use_signal(|| Option::<String>::None);
    let mut ocr_saved_path = use_signal(|| Option::<String>::None);
    let mut ocr_seq = use_signal(|| 0u64);

    let kind = entry.kind.clone();
    let ext = entry.ext.to_lowercase();
    let is_pdf = kind == "pdf" || ext == "pdf";
    let can_ocr = !entry.is_dir && ocr_supported_ext(&ext);
    let is_markdown = ext == "md" || ext == "markdown";
    let is_csv = ext == "csv" || ext == "tsv";
    let is_ooxml = matches!(ext.as_str(), "docx" | "xlsx" | "pptx");
    let is_legacy_office = matches!(ext.as_str(), "doc" | "xls" | "ppt" | "odt" | "ods" | "odp" | "rtf");
    let is_doc_reader = is_pdf || is_ooxml || is_csv;
    let csv_delim = if ext == "tsv" { '\t' } else { ',' };
    let ext_mime = office_mime(&ext).to_string();
    let (badge_label, badge_cls) = format_badge(&ext, &kind);
    let raw_url = api.fs_raw_url(&entry.path);

    let api_effect = api.clone();
    let effect_path = entry.path.clone();
    let effect_kind = entry.kind.clone();
    let effect_is_pdf = is_pdf;
    let effect_is_csv = is_csv;
    let effect_is_ooxml = is_ooxml;

    use_effect(move || {
        let path = effect_path.clone();
        let kind = effect_kind.clone();
        text_res.set(None);
        office_res.set(None);
        active_sheet.set(0);
        pdf_page_count.set(0);
        pdf_show_limit.set(40);
        zoom.set(1.0);
        menu_open.set(false);
        find_open.set(false);
        find_query.set(String::new());
        info_open.set(false);
        error.set(None);
        loading.set(false);
        let next_ocr_seq = ocr_seq.peek().wrapping_add(1);
        ocr_seq.set(next_ocr_seq);
        ocr_busy.set(false);
        ocr_error.set(None);
        ocr_saved_path.set(None);

        if effect_is_ooxml {
            loading.set(true);
            let api = api_effect.clone();
            spawn(async move {
                match api.fs_office_preview(&path).await {
                    Ok(res) => office_res.set(Some(res)),
                    Err(err) => error.set(Some(err)),
                }
                loading.set(false);
            });
        } else if kind == "text" || effect_is_csv {
            loading.set(true);
            let api = api_effect.clone();
            spawn(async move {
                match api.fs_text(&path, 256 * 1024).await {
                    Ok(res) => text_res.set(Some(res)),
                    Err(err) => error.set(Some(err)),
                }
                loading.set(false);
            });
        } else if effect_is_pdf {
            loading.set(false);
            let raw_pdf_url = api_effect.fs_raw_url(&path);
            let url_json = serde_json::to_string(&raw_pdf_url).unwrap_or_else(|_| "\"\"".to_string());
            let js = format!(
                "setTimeout(function(){{ if (window.FastMojoPdfViewer) window.FastMojoPdfViewer.mount('gdoc-pdfjs-stage', {url_json}, 1.0); }}, 40);"
            );
            spawn(async move {
                let _ = document::eval(&js).await;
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
    let path_for_ext_body = entry.path.clone();
    let path_for_ext_menu = entry.path.clone();
    let path_for_share = entry.path.clone();
    let path_for_copy = entry.path.clone();
    let path_for_print = entry.path.clone();
    let mime_for_ext_body = ext_mime.clone();
    let mime_for_ext_menu = ext_mime.clone();
    let mime_for_share = ext_mime.clone();
    let mime_for_print = ext_mime.clone();
    let is_pptx = ext == "pptx";
    let is_docx = ext == "docx";
    let api_media = api.clone();

    let ocr_entry_path = entry.path.clone();
    let ocr_entry_name = entry.name.clone();
    let api_ocr = api.clone();
    let toast_ocr = toast.clone();
    let run_ocr = Callback::new(move |_: ()| {
        if ocr_busy() {
            return;
        }
        let api = api_ocr.clone();
        let path = ocr_entry_path.clone();
        let name = ocr_entry_name.clone();
        let mut ts = toast_ocr.clone();
        let seq = ocr_seq();
        ocr_busy.set(true);
        ocr_error.set(None);
        ocr_saved_path.set(None);
        spawn(async move {
            let result: Result<String, String> = async {
                let bytes = api.fs_fetch_bytes(&path).await?;
                let res = api.pdf_ocr(&name, bytes, "txt", "").await?;
                if !res.success {
                    return Err(res.error.unwrap_or_else(|| "OCR failed".to_string()));
                }
                let text = res.text.unwrap_or_default();
                let trimmed = text.trim();
                if trimmed.is_empty() || trimmed == "(No text detected)" {
                    return Err("No readable text found via local OCR".to_string());
                }
                let content = ocr_note_markdown(&name, &path, trimmed);
                let existing_items = api.list_vault().await.unwrap_or_default();
                let mut existing = Vec::new();
                collect_vault_note_paths(&existing_items, &mut existing);
                let base = format!("OCR_{}", sanitize_ocr_stem(&name));
                let mut suffix = 1usize;
                let note_path = loop {
                    if suffix > 500 {
                        return Err("Could not find a free note name in Vault".to_string());
                    }
                    let candidate = if suffix == 1 {
                        format!("{base}.md")
                    } else {
                        format!("{base}_{suffix}.md")
                    };
                    let candidate_key = candidate.to_lowercase();
                    if existing.iter().any(|p| p == &candidate_key) {
                        suffix += 1;
                        continue;
                    }
                    match api.create_vault(&candidate, &content, "file").await {
                        Ok(resp) if resp.success => break resp.path.unwrap_or(candidate),
                        Ok(_) => return Err("Could not save OCR note to Vault".to_string()),
                        Err(e) if e.contains("409") => {
                            existing.push(candidate_key);
                            suffix += 1;
                        }
                        Err(e) => return Err(e),
                    }
                };
                Ok(note_path)
            }
            .await;
            if *ocr_seq.peek() != seq {
                return;
            }
            match result {
                Ok(note_path) => {
                    ocr_saved_path.set(Some(note_path.clone()));
                    ts.success(format!("OCR note saved to Vault: {note_path}"));
                }
                Err(err) => {
                    ocr_error.set(Some(err.clone()));
                    ts.error(err);
                }
            }
            ocr_busy.set(false);
        });
    });
    let open_ocr_note = Callback::new(move |_: ()| {
        if let Some(note_path) = ocr_saved_path() {
            handoff.pending.write().vault_open_path = Some(note_path);
            on_close.call(());
            nav.push(Route::Vault {});
        }
    });

    let total_pdf_pages = pdf_page_count();
    let _pdf_shown_pages = total_pdf_pages.min(pdf_show_limit());
    let zoom_pct = (zoom() * 100.0).round() as i32;
    let ocr_action_label = if ocr_busy() {
        "Extracting text offline."
    } else {
        "Extract text to Vault (offline OCR)"
    };
    let find_q_lower = find_query.read().trim().to_lowercase();

    let subtitle_text = if is_pdf && pdf_page_count() > 0 {
        format!("{total_pdf_pages} pages · {size_label}")
    } else if is_ooxml {
        if let Some(ref o) = *office_res.read() {
            match o.kind.as_str() {
                "xlsx" => format!("{} sheet(s) · {size_label}", o.sections.len()),
                "pptx" => format!("{} slide(s) · {size_label}", o.sections.len()),
                _ => format!("Document · {size_label}"),
            }
        } else {
            size_label.clone()
        }
    } else {
        size_label.clone()
    };

    let _pdf_zoom_style = if (zoom() - 1.0).abs() < 0.01 {
        "max-width: 100%; max-height: 100%; width: auto; height: auto;".to_string()
    } else {
        format!(
            "width: {:.0}%; max-width: none; max-height: none; height: auto;",
            zoom() * 100.0
        )
    };

    let use_google_shell = is_doc_reader || kind == "text" || is_legacy_office || kind == "image";
    let close_reader = Callback::new(move |_: ()| {
        spawn(async move {
            let _ = document::eval("if (window.FastMojoPdfViewer) window.FastMojoPdfViewer.destroy();").await;
            let _ = document::eval(reset_viewport_zoom_js()).await;
        });
        on_close.call(());
    });

    let is_pdf_zoom = is_pdf;
    use_effect(move || {
        let z = zoom();
        if is_pdf_zoom {
            let js = format!("if (window.FastMojoPdfViewer) window.FastMojoPdfViewer.setZoom({z:.2});");
            spawn(async move {
                let _ = document::eval(&js).await;
            });
        }
    });

    let dialog_class = if use_google_shell {
        match (dark_reader(), print_layout()) {
            (true, true) => "fs-quicklook-dialog gdoc-shell is-fullscreen is-dark-reader is-print-layout",
            (true, false) => "fs-quicklook-dialog gdoc-shell is-fullscreen is-dark-reader",
            (false, true) => "fs-quicklook-dialog gdoc-shell is-fullscreen is-print-layout",
            (false, false) => "fs-quicklook-dialog gdoc-shell is-fullscreen",
        }
    } else {
        "fs-quicklook-dialog"
    };
    let backdrop_class = if use_google_shell {
        "modal-backdrop fs-quicklook-backdrop gdoc-backdrop is-fullscreen"
    } else {
        "modal-backdrop fs-quicklook-backdrop"
    };

    rsx! {
        div {
            class: "{backdrop_class}",
            onclick: move |_| {
                if menu_open() {
                    menu_open.set(false);
                } else {
                    close_reader.call(());
                }
            },
            div {
                class: "{dialog_class}",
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
                        if menu_open() {
                            menu_open.set(false);
                        } else if find_open() {
                            find_open.set(false);
                            find_query.set(String::new());
                        } else {
                            close_reader.call(());
                        }
                    }
                },

                // ---- Top Header (Google Docs / Sheets / Slides / Drive style) ----
                div { class: if use_google_shell { "gdoc-topbar" } else { "fs-quicklook-header" },
                    if use_google_shell {
                        button {
                            class: "gdoc-icon-btn",
                            r#type: "button",
                            title: "Back",
                            aria_label: "Back",
                            onclick: move |_| close_reader.call(()),
                            Icon { kind: IconKind::ChevronLeft, size: 22 }
                        }
                        span { class: "gdoc-format-badge {badge_cls}", "{badge_label}" }
                        div { class: "gdoc-title-col",
                            span { class: "gdoc-title", "{entry.name}" }
                            span { class: "gdoc-subtitle", "{subtitle_text}" }
                        }
                        div { class: "gdoc-topbar-actions",
                            if can_ocr {
                                button {
                                    class: if ocr_busy() { "gdoc-icon-btn active" } else { "gdoc-icon-btn" },
                                    r#type: "button",
                                    title: "{ocr_action_label}",
                                    aria_label: "{ocr_action_label}",
                                    disabled: ocr_busy(),
                                    onclick: move |_| {
                                        menu_open.set(false);
                                        run_ocr.call(());
                                    },
                                    Icon { kind: IconKind::File, size: 20 }
                                }
                            }
                            button {
                                class: if find_open() { "gdoc-icon-btn active" } else { "gdoc-icon-btn" },
                                r#type: "button",
                                title: "Find in file",
                                aria_label: "Find in file",
                                onclick: move |_| {
                                    let next = !find_open();
                                    find_open.set(next);
                                    menu_open.set(false);
                                    if !next {
                                        find_query.set(String::new());
                                    }
                                },
                                Icon { kind: IconKind::Search, size: 20 }
                            }
                            div { class: "gdoc-menu-anchor",
                                button {
                                    class: if menu_open() { "gdoc-icon-btn active" } else { "gdoc-icon-btn" },
                                    r#type: "button",
                                    title: "More options",
                                    aria_label: "More options",
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        menu_open.set(!menu_open());
                                    },
                                    span { class: "gdoc-dots", "⋮" }
                                }
                                if menu_open() {
                                    div {
                                        class: "gdoc-menu",
                                        onclick: move |e| e.stop_propagation(),
                                        button {
                                            class: "gdoc-menu-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                find_open.set(true);
                                                menu_open.set(false);
                                            },
                                            Icon { kind: IconKind::Search, size: 17 }
                                            span { "Find in file" }
                                        }
                                        if can_ocr {
                                            button {
                                                class: "gdoc-menu-item",
                                                r#type: "button",
                                                disabled: ocr_busy(),
                                                onclick: move |_| {
                                                    menu_open.set(false);
                                                    run_ocr.call(());
                                                },
                                                Icon { kind: IconKind::File, size: 17 }
                                                span { if ocr_busy() { "Extracting text offline." } else { "Extract text to Vault (OCR)" } }
                                            }
                                        }
                                        if is_pdf || is_ooxml {
                                            div { class: "gdoc-menu-row",
                                                span { class: "gdoc-menu-label", "Zoom ({zoom_pct}%)" }
                                                div { class: "gdoc-zoom-btns",
                                                    button {
                                                        class: "gdoc-zoom-btn",
                                                        r#type: "button",
                                                        disabled: zoom() <= 0.75,
                                                        onclick: move |_| zoom.set((zoom() - 0.25).max(0.75)),
                                                        "−"
                                                    }
                                                    button {
                                                        class: "gdoc-zoom-btn",
                                                        r#type: "button",
                                                        onclick: move |_| zoom.set(1.0),
                                                        "Reset"
                                                    }
                                                    button {
                                                        class: "gdoc-zoom-btn",
                                                        r#type: "button",
                                                        disabled: zoom() >= 2.5,
                                                        onclick: move |_| zoom.set((zoom() + 0.25).min(2.5)),
                                                        "+"
                                                    }
                                                }
                                            }
                                        }
                                        button {
                                            class: "gdoc-menu-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                menu_open.set(false);
                                                let js = share_external_native_js(&path_for_share, &mime_for_share);
                                                spawn(async move {
                                                    let _ = document::eval(&js).await;
                                                });
                                            },
                                            Icon { kind: IconKind::Share, size: 17 }
                                            span { "Share" }
                                        }
                                        if is_pdf || is_pptx {
                                            div { class: "gdoc-menu-row",
                                                span { class: "gdoc-menu-label", if is_pdf { "Go to page" } else { "Go to slide" } }
                                                div { class: "gdoc-zoom-btns",
                                                    input {
                                                        class: "gdoc-jump-input",
                                                        r#type: "number",
                                                        min: "1",
                                                        placeholder: "#",
                                                        value: "{jump_input}",
                                                        oninput: move |e| jump_input.set(e.value()),
                                                    }
                                                    button {
                                                        class: "gdoc-zoom-btn",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            if let Ok(n) = jump_input().trim().parse::<usize>() {
                                                                let target_id = if is_pdf {
                                                                    format!("gdoc-pdfp-{n}")
                                                                } else {
                                                                    format!("gdoc-sl-{n}")
                                                                };
                                                                let js = format!("var el=document.getElementById('{target_id}'); if(el) el.scrollIntoView({{behavior:'smooth',block:'start'}});");
                                                                menu_open.set(false);
                                                                spawn(async move {
                                                                    let _ = document::eval(&js).await;
                                                                });
                                                            }
                                                        },
                                                        "Go"
                                                    }
                                                }
                                            }
                                        }
                                        if is_docx || is_pptx || kind == "text" {
                                            button {
                                                class: "gdoc-menu-item",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    let mut collected = String::new();
                                                    if let Some(ref tr) = *text_res.read() {
                                                        collected = tr.content.clone();
                                                    } else if let Some(ref od) = *office_res.read() {
                                                        for s in &od.sections {
                                                            if !s.title.is_empty() && od.kind == "pptx" {
                                                                collected.push_str(&format!("\n--- {} ---\n", s.title));
                                                            }
                                                            for b in &s.blocks {
                                                                collected.push_str(&b.text);
                                                                collected.push('\n');
                                                            }
                                                        }
                                                    }
                                                    let js = copy_text_js(&collected);
                                                    menu_open.set(false);
                                                    spawn(async move {
                                                        let _ = document::eval(&js).await;
                                                    });
                                                    toast.success("Copied text");
                                                },
                                                Icon { kind: IconKind::File, size: 17 }
                                                span { "Copy all text" }
                                            }
                                            button {
                                                class: "gdoc-menu-item",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    dark_reader.set(!dark_reader());
                                                    menu_open.set(false);
                                                },
                                                Icon { kind: IconKind::Edit, size: 17 }
                                                span { if dark_reader() { "Light reading mode" } else { "Dark reading mode" } }
                                            }
                                            if is_docx {
                                                button {
                                                    class: "gdoc-menu-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        print_layout.set(!print_layout());
                                                        menu_open.set(false);
                                                    },
                                                    Icon { kind: IconKind::File, size: 17 }
                                                    span { if print_layout() { "Web layout (continuous)" } else { "Print layout (page view)" } }
                                                }
                                            }
                                        }
                                        button {
                                            class: "gdoc-menu-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                let js = copy_text_js(&path_for_copy);
                                                menu_open.set(false);
                                                spawn(async move {
                                                    let _ = document::eval(&js).await;
                                                });
                                                toast.success("Copied file path");
                                            },
                                            Icon { kind: IconKind::Folder, size: 17 }
                                            span { "Copy file path" }
                                        }
                                        button {
                                            class: "gdoc-menu-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                let p_json = serde_json::to_string(&path_for_print).unwrap_or_else(|_| "\"\"".to_string());
                                                let m_json = serde_json::to_string(&mime_for_print).unwrap_or_else(|_| "\"\"".to_string());
                                                let js = format!(
                                                    "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'print_external_file', path: {p_json}, mime: {m_json} }})); }} else {{ window.print(); }}"
                                                );
                                                menu_open.set(false);
                                                spawn(async move {
                                                    let _ = document::eval(&js).await;
                                                });
                                            },
                                            Icon { kind: IconKind::Download, size: 17 }
                                            span { "Print" }
                                        }
                                        button {
                                            class: "gdoc-menu-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                menu_open.set(false);
                                                let js = open_external_native_js(&path_for_ext_menu, &mime_for_ext_menu);
                                                spawn(async move {
                                                    let _ = document::eval(&js).await;
                                                });
                                            },
                                            Icon { kind: IconKind::Share, size: 17 }
                                            span { "Open with app" }
                                        }
                                        a {
                                            class: "gdoc-menu-item",
                                            href: "{raw_url}",
                                            download: "{entry.name}",
                                            onclick: move |_| menu_open.set(false),
                                            Icon { kind: IconKind::Download, size: 17 }
                                            span { "Download" }
                                        }
                                        button {
                                            class: "gdoc-menu-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                info_open.set(!info_open());
                                                menu_open.set(false);
                                            },
                                            Icon { kind: IconKind::File, size: 17 }
                                            span { "File details" }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "fs-quicklook-title",
                            Icon { kind: kind_icon(&kind, entry.is_dir), size: 18 }
                            span { class: "fs-quicklook-name", "{entry.name}" }
                        }
                        div { class: "fs-quicklook-header-actions",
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
                }

                // ---- Inline Find Bar ----
                if use_google_shell && find_open() {
                    div { class: "gdoc-find-bar",
                        Icon { kind: IconKind::Search, size: 16 }
                        input {
                            class: "gdoc-find-input",
                            r#type: "text",
                            placeholder: "Search text in file…",
                            value: "{find_query}",
                            oninput: move |e| find_query.set(e.value()),
                        }
                        if !find_query().is_empty() {
                            button {
                                class: "gdoc-icon-btn sm",
                                r#type: "button",
                                onclick: move |_| find_query.set(String::new()),
                                Icon { kind: IconKind::Close, size: 15 }
                            }
                        }
                    }
                }

                // ---- File Details Banner (from ⋮ menu) ----
                if use_google_shell && info_open() {
                    div { class: "gdoc-info-bar",
                        div { class: "gdoc-info-grid",
                            span { strong { "Size: " } "{size_label}" }
                            span { strong { "Modified: " } "{modified_label}" }
                            span { class: "gdoc-info-path", strong { "Path: " } "{entry.path}" }
                        }
                        button {
                            class: "gdoc-icon-btn sm",
                            r#type: "button",
                            onclick: move |_| info_open.set(false),
                            Icon { kind: IconKind::Close, size: 15 }
                        }
                    }
                }

                // ---- Offline OCR-to-Vault Status Banner ----
                if use_google_shell && can_ocr && (ocr_busy() || ocr_error().is_some() || ocr_saved_path().is_some()) {
                    if ocr_busy() {
                        div { class: "gdoc-ocr-bar is-busy",
                            span { class: "gdoc-ocr-spinner" }
                            span { class: "gdoc-ocr-text", "Extracting text offline on-device and saving to Vault." }
                        }
                    } else if let Some(err) = ocr_error() {
                        div { class: "gdoc-ocr-bar is-error",
                            Icon { kind: IconKind::Alert, size: 17 }
                            span { class: "gdoc-ocr-text", "{err}" }
                            button {
                                class: "gdoc-icon-btn sm",
                                r#type: "button",
                                title: "Dismiss",
                                aria_label: "Dismiss OCR error",
                                onclick: move |_| ocr_error.set(None),
                                Icon { kind: IconKind::Close, size: 15 }
                            }
                        }
                    } else if let Some(note_path) = ocr_saved_path() {
                        div { class: "gdoc-ocr-bar is-saved",
                            Icon { kind: IconKind::Check, size: 17 }
                            span { class: "gdoc-ocr-text", "Saved to Vault: {note_path}" }
                            button {
                                class: "gdoc-ocr-open",
                                r#type: "button",
                                onclick: move |_| open_ocr_note.call(()),
                                Icon { kind: IconKind::Vault, size: 14 }
                                span { "Open note" }
                            }
                            button {
                                class: "gdoc-icon-btn sm",
                                r#type: "button",
                                title: "Dismiss",
                                aria_label: "Dismiss OCR result",
                                onclick: move |_| ocr_saved_path.set(None),
                                Icon { kind: IconKind::Close, size: 15 }
                            }
                        }
                    }
                }

                // ---- Main Content Stage ----
                div { class: if use_google_shell { "gdoc-body" } else { "fs-quicklook-body" },
                    if loading() && !is_pdf {
                        div { class: "fs-quicklook-loading", "Opening {badge_label}…" }
                    } else if let Some(err) = error() {
                        div { class: "fs-quicklook-error",
                            Icon { kind: IconKind::Alert, size: 28 }
                            p { "{err}" }
                            if is_ooxml || is_legacy_office || is_pdf {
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
                            }
                        }
                    } else if is_pdf {
                        div {
                            id: "gdoc-pdfjs-stage",
                            class: "gdoc-pdf-stage",
                        }
                    } else if is_ooxml {
                        if let Some(doc) = office_res() {
                            match doc.kind.as_str() {
                                "docx" => {
                                    let page_count = doc.sections.len();
                                    rsx! {
                                        div { class: "gdoc-paper-stage",
                                            if doc.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview capped for speed. Use ⋮ → Open with app for full file." }
                                            }
                                            for (pi, s) in doc.sections.iter().enumerate() {
                                                div {
                                                    key: "dpage-{pi}",
                                                    class: "gdoc-paper-sheet",
                                                    style: "font-size: {zoom_pct}%;",
                                                    if page_count > 1 && print_layout() {
                                                        span { class: "gdoc-page-num-pill", "Page {pi + 1} / {page_count}" }
                                                    }
                                                    for (bi, blk) in s.blocks.iter().enumerate() {
                                                        if find_q_lower.is_empty() || blk.text.to_lowercase().contains(&find_q_lower) {
                                                            if blk.kind == "heading" {
                                                                h2 { key: "db-{pi}-{bi}", class: "gdoc-heading",
                                                                    if blk.runs.is_empty() {
                                                                        "{blk.text}"
                                                                    } else {
                                                                        for (ri, r) in blk.runs.iter().enumerate() {
                                                                            span { key: "dr-{pi}-{bi}-{ri}", style: "{docx_run_style(r, dark_reader())}", "{r.text}" }
                                                                        }
                                                                    }
                                                                }
                                                            } else if blk.kind == "list" {
                                                                p { key: "db-{pi}-{bi}", class: "gdoc-list-item",
                                                                    if blk.runs.is_empty() {
                                                                        "• {blk.text}"
                                                                    } else {
                                                                        "• "
                                                                        for (ri, r) in blk.runs.iter().enumerate() {
                                                                            span { key: "dr-{pi}-{bi}-{ri}", style: "{docx_run_style(r, dark_reader())}", "{r.text}" }
                                                                        }
                                                                    }
                                                                }
                                                            } else {
                                                                p { key: "db-{pi}-{bi}", class: "gdoc-para",
                                                                    if blk.runs.is_empty() {
                                                                        "{blk.text}"
                                                                    } else {
                                                                        for (ri, r) in blk.runs.iter().enumerate() {
                                                                            span { key: "dr-{pi}-{bi}-{ri}", style: "{docx_run_style(r, dark_reader())}", "{r.text}" }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if !s.rows.is_empty() {
                                                        div { class: "gdoc-inline-table-wrap",
                                                            table { class: "gdoc-sheet-table",
                                                                tbody {
                                                                    for (ri, row) in s.rows.iter().enumerate() {
                                                                        tr { key: "dt-{pi}-{ri}",
                                                                            for (ci, cell) in row.iter().enumerate() {
                                                                                td { key: "dc-{pi}-{ri}-{ci}", "{cell}" }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if !s.images.is_empty() {
                                                        div { class: "gdoc-media-grid",
                                                            for (ii, src) in s.images.iter().enumerate() {
                                                                img {
                                                                    key: "dimg-{pi}-{ii}",
                                                                    class: "gdoc-media-img",
                                                                    src: "{src}",
                                                                    alt: "",
                                                                    loading: "lazy",
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if !s.links.is_empty() {
                                                        div { class: "gdoc-links-bar",
                                                            span { class: "gdoc-links-title", "Links" }
                                                            for (li, href) in s.links.iter().enumerate() {
                                                                a {
                                                                    key: "dlnk-{pi}-{li}",
                                                                    class: "gdoc-link-pill",
                                                                    href: "{href}",
                                                                    target: "_blank",
                                                                    rel: "noopener noreferrer",
                                                                    "{href}"
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if s.blocks.is_empty() && s.rows.is_empty() && s.images.is_empty() {
                                                        p { class: "gdoc-empty-note", "No readable text found in this document." }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                "xlsx" => {
                                    let sheet_idx = active_sheet().min(doc.sections.len().saturating_sub(1));
                                    let cur_sheet = doc.sections.get(sheet_idx).cloned();
                                    let headers = cur_sheet
                                        .as_ref()
                                        .and_then(|s| s.rows.first().cloned())
                                        .unwrap_or_default();
                                    let body_rows: Vec<(usize, Vec<String>)> = cur_sheet
                                        .as_ref()
                                        .map(|s| {
                                            s.rows
                                                .iter()
                                                .skip(1)
                                                .enumerate()
                                                .filter(|(_, r)| {
                                                    find_q_lower.is_empty()
                                                        || r.iter().any(|c| c.to_lowercase().contains(&find_q_lower))
                                                })
                                                .map(|(i, r)| (i + 2, r.clone()))
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    rsx! {
                                        div { class: "gdoc-sheet-stage",
                                            if doc.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview capped (10 sheets / 200 rows). Use ⋮ → Open with app for full workbook." }
                                            }
                                            div { class: "gdoc-sheet-scroll",
                                                table { class: "gdoc-sheet-table",
                                                    if !headers.is_empty() {
                                                        thead {
                                                            tr {
                                                                th { class: "gdoc-row-num", "1" }
                                                                for (ci, h) in headers.iter().enumerate() {
                                                                    th { key: "xh-{ci}", "{h}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    tbody {
                                                        for (rnum, row) in body_rows.iter() {
                                                            tr { key: "xr-{rnum}",
                                                                td { class: "gdoc-row-num", "{rnum}" }
                                                                for (ci, cell) in row.iter().enumerate() {
                                                                    td { key: "xc-{rnum}-{ci}", "{cell}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            if doc.sections.len() > 1 {
                                                div { class: "gdoc-sheet-tabs",
                                                    for (si, s) in doc.sections.iter().enumerate() {
                                                        button {
                                                            key: "stab-{si}",
                                                            class: if si == sheet_idx { "gdoc-sheet-tab active" } else { "gdoc-sheet-tab" },
                                                            r#type: "button",
                                                            onclick: move |_| active_sheet.set(si),
                                                            "{s.title}"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                "pptx" => {
                                    let sw = if doc.slide_w > 10.0 { doc.slide_w } else { 960.0 };
                                    let sh = if doc.slide_h > 10.0 { doc.slide_h } else { 540.0 };
                                    let total_slides = doc.sections.len().max(1);
                                    rsx! {
                                        div {
                                            class: "gdoc-slides-stage",
                                            ontouchstart: move |e: TouchEvent| {
                                                if let Some(t) = e.data().touches().first() {
                                                    let c = t.client_coordinates();
                                                    slide_touch_start.set(Some((c.x, c.y)));
                                                }
                                            },
                                            ontouchend: move |e: TouchEvent| {
                                                if let (Some((sx, sy)), Some(t)) = (slide_touch_start(), e.data().touches_changed().first()) {
                                                    let c = t.client_coordinates();
                                                    let dx = c.x - sx;
                                                    let dy = c.y - sy;
                                                    if dx.abs() > 55.0 && dx.abs() > dy.abs() * 1.4 {
                                                        let cur = slide_cursor();
                                                        let next = if dx < 0.0 {
                                                            (cur + 1).min(total_slides)
                                                        } else {
                                                            cur.saturating_sub(1).max(1)
                                                        };
                                                        slide_cursor.set(next);
                                                        let js = format!("var el=document.getElementById('gdoc-sl-{next}'); if(el) el.scrollIntoView({{behavior:'smooth',block:'start'}});");
                                                        let _ = document::eval(&js);
                                                    }
                                                }
                                                slide_touch_start.set(None);
                                            },
                                            if doc.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview capped at 120 slides. Use ⋮ → Open with app for full deck." }
                                            }
                                            for (si, s) in doc.sections.iter().enumerate() {
                                                if find_q_lower.is_empty() || s.blocks.iter().any(|b| b.text.to_lowercase().contains(&find_q_lower)) {
                                                    if !s.elements.is_empty() {
                                                        {
                                                            let bg_style = if !s.bg_color.is_empty() && !dark_reader() {
                                                                format!("aspect-ratio: {sw:.0} / {sh:.0}; background: {};", s.bg_color)
                                                            } else {
                                                                format!("aspect-ratio: {sw:.0} / {sh:.0};")
                                                            };
                                                            rsx! {
                                                                div {
                                                                    id: "gdoc-sl-{si + 1}",
                                                                    key: "sl-{si}",
                                                                    class: "gdoc-slide-canvas",
                                                                    style: "{bg_style}",
                                                                    span { class: "gdoc-slide-canvas-badge", "{si + 1}" }
                                                                    for (ei, el) in s.elements.iter().enumerate() {
                                                                        {
                                                                            let lp = ((el.x / sw) * 100.0).max(0.0);
                                                                            let tp = ((el.y / sh) * 100.0).max(0.0);
                                                                            let wp = (el.w / sw) * 100.0;
                                                                            let hp = (el.h / sh) * 100.0;
                                                                            match el.kind.as_str() {
                                                                                "bg_image" => {
                                                                                    rsx! {
                                                                                        img {
                                                                                            key: "sel-{si}-{ei}",
                                                                                            class: "gdoc-slide-el is-bg-img",
                                                                                            style: "left:0;top:0;width:100%;height:100%;object-fit:cover;z-index:0;pointer-events:none;",
                                                                                            src: "{el.src}",
                                                                                            alt: "",
                                                                                            loading: "lazy",
                                                                                        }
                                                                                    }
                                                                                }
                                                                                "image" => {
                                                                                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;");
                                                                                    rsx! {
                                                                                        img {
                                                                                            key: "sel-{si}-{ei}",
                                                                                            class: "gdoc-slide-el is-img",
                                                                                            style: "{st}",
                                                                                            src: "{el.src}",
                                                                                            alt: "",
                                                                                            loading: "lazy",
                                                                                        }
                                                                                    }
                                                                                }
                                                                                "rect" => {
                                                                                    let rad = match el.shape.as_str() {
                                                                                        "ellipse" => "border-radius:50%;",
                                                                                        "roundRect" => "border-radius:12px;",
                                                                                        _ => "",
                                                                                    };
                                                                                    let bg = if !el.fill.is_empty() && !dark_reader() {
                        format!("background:{};", el.fill)
                    } else {
                        String::new()
                    };
                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;{bg}{rad}");
                    let has_text = !el.text.is_empty() || !el.runs.is_empty();
                                                                                    rsx! {
                                                                                        div { key: "sel-{si}-{ei}", class: if has_text { "gdoc-slide-el is-text" } else { "gdoc-slide-el" }, style: "{st}",
                            if has_text {
                                if el.runs.is_empty() {
                                    div { "{el.text}" }
                                } else {
                                    for (ri, r) in el.runs.iter().enumerate() {
                                        {
                                            let mut rs = css_font_family(&r.font_family);
                                            if r.font_size > 1.0 {
                                                let rfs = (r.font_size / sw) * 100.0;
                                                rs.push_str(&format!("font-size:{rfs:.2}cqw;"));
                                            }
                                            if !r.color.is_empty() && !dark_reader() {
                                                rs.push_str(&format!("color:{};", r.color));
                                            }
                                            if r.bold {
                                                rs.push_str("font-weight:700;");
                                            } else {
                                                rs.push_str("font-weight:400;");
                                            }
                                            if r.italic { rs.push_str("font-style:italic;"); }
                                            if r.underline { rs.push_str("text-decoration:underline;"); }
                                            rsx! { span { key: "sr-{si}-{ei}-{ri}", style: "{rs}", "{r.text}" } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "arrow" => {
                    let dir = match el.shape.as_str() {
                        "rightArrow" => "is-dir-right",
                        "leftArrow" => "is-dir-left",
                        "upArrow" => "is-dir-up",
                        "downArrow" => "is-dir-down",
                        _ => "is-dir-complex",
                    };
                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;color:{}", el.color);
                    rsx! {
                        div { key: "sel-{si}-{ei}", class: format!("gdoc-slide-el is-arrow {dir}"), style: "{st}" }
                    }
                }
                "connector" => {
                    let wp = (el.w / sw) * 100.0;
                    let hp = (el.h / sh) * 100.0;
                    let rot = if wp > hp { "rotate(0deg)" } else { "rotate(90deg)" };
                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;transform:{rot};transform-origin:top left;color:{}", el.color);
                    rsx! {
                        div { key: "sel-{si}-{ei}", class: "gdoc-slide-el is-connector", style: "{st}" }
                    }
                }
                "callout" => {
                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;background:{};color:#ffffff", el.fill);
                    rsx! {
                        div { key: "sel-{si}-{ei}", class: "gdoc-slide-el is-callout", style: "{st}", "{el.text}" }
                    }
                }
                                                                                "chart" => {
                                                                                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;");
                                                                                    let lines: Vec<&str> = el.text.lines().collect();
                                                                                    rsx! {
                                                                                        div { key: "sel-{si}-{ei}", class: "gdoc-slide-el gdoc-slide-special is-chart", style: "{st}",
                                                                                            span { class: "gdoc-slide-special-tag", "Chart" }
                                                                                            if let Some(title) = lines.first() {
                                                                                                div { class: "gdoc-slide-special-title", "{title}" }
                                                                                            }
                                                                                            div { class: "gdoc-slide-special-body",
                                                                                                for (li, line) in lines.iter().skip(1).enumerate() {
                                                                                                    div { key: "scl-{si}-{ei}-{li}", "{line}" }
                                                                                                }
                                                                                            }
                                                                                        }
                                                                                    }
                                                                                }
                                                                                "diagram" => {
                                                                                    let st = format!("left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;");
                                                                                    let lines: Vec<&str> = el.text.lines().collect();
                                                                                    rsx! {
                                                                                        div { key: "sel-{si}-{ei}", class: "gdoc-slide-el gdoc-slide-special is-diagram", style: "{st}",
                                                                                            span { class: "gdoc-slide-special-tag", "SmartArt" }
                                                                                            div { class: "gdoc-slide-special-body",
                                                                                                for (li, line) in lines.iter().enumerate() {
                                                                                                    div { key: "sdl-{si}-{ei}-{li}", "{line}" }
                                                                                                }
                                                                                            }
                                                                                        }
                                                                                    }
                                                                                }
                                                                                _ => {
                                                                                    let fs_cqw = if el.font_size > 1.0 {
                                                                                        (el.font_size / sw) * 100.0
                                                                                    } else {
                                                                                        1.85
                                                                                    };
                                                                                    let fw = if el.runs.is_empty() && el.bold { "700" } else { "400" };
                                                                                    let col = if !el.color.is_empty() && !dark_reader() {
                                                                                        el.color.as_str()
                                                                                    } else if dark_reader() {
                                                                                        "#f1f5f9"
                                                                                    } else {
                                                                                        "#111827"
                                                                                    };
                                                                                    let bg = if !el.fill.is_empty() && !dark_reader() {
                                                                                        format!("background:{};", el.fill)
                                                                                    } else {
                                                                                        String::new()
                                                                                    };
                                                                                    let rad = match el.shape.as_str() {
                                                                                        "ellipse" => "border-radius:50%;",
                                                                                        "roundRect" => "border-radius:12px;",
                                                                                        _ => "",
                                                                                    };
                                                                                    let ff = css_font_family(&el.font_family);
                                                                                    let lh = if el.line_spacing > 0.5 { el.line_spacing } else { 1.2 };
                                                                                    let wrap_css = if el.no_wrap {
                                                                                        "white-space:nowrap;overflow:visible;padding:0;".to_string()
                                                                                    } else {
                                                                                        "white-space:pre-wrap;overflow-wrap:anywhere;".to_string()
                                                                                    };
                                                                                    let st = format!(
                                                                                        "left:{lp:.2}%;top:{tp:.2}%;width:{wp:.2}%;height:{hp:.2}%;font-size:{fs_cqw:.2}cqw;font-weight:{fw};color:{col};text-align:{};line-height:{lh:.2};{wrap_css}{ff}{bg}{rad}",
                                                                                        el.align
                                                                                    );
                                                                                    rsx! {
                                                                                        div { key: "sel-{si}-{ei}", class: "gdoc-slide-el is-text", style: "{st}",
                                                                                            if el.runs.is_empty() {
                                                                                                "{el.text}"
                                                                                            } else {
                                                                                                for (ri, r) in el.runs.iter().enumerate() {
                                                                                                    {
                                                                                                        let mut rs = css_font_family(&r.font_family);
                                                                                                        if r.font_size > 1.0 {
                                                                                                            let rfs = (r.font_size / sw) * 100.0;
                                                                                                            rs.push_str(&format!("font-size:{rfs:.2}cqw;"));
                                                                                                        }
                                                                                                        if !r.color.is_empty() && !dark_reader() {
                                                                                                            rs.push_str(&format!("color:{};", r.color));
                                                                                                        }
                                                                                                        if r.bold {
                                                                                                            rs.push_str("font-weight:700;");
                                                                                                        } else {
                                                                                                            rs.push_str("font-weight:400;");
                                                                                                        }
                                                                                                        if r.italic { rs.push_str("font-style:italic;"); }
                                                                                                        if r.underline { rs.push_str("text-decoration:underline;"); }
                                                                                                        rsx! { span { key: "sr-{si}-{ei}-{ri}", style: "{rs}", "{r.text}" } }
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
                                                                if !s.elements.iter().any(|e| e.kind == "text" || (e.kind == "rect" && !e.text.is_empty())) && !s.blocks.is_empty() {
                                                                    div {
                                                                        style: "position:absolute;inset:7% 6% 9% 6%;z-index:2;padding:12px 14px;border-radius:10px;background:rgba(255,255,255,0.9);color:#111827;overflow:hidden;display:flex;flex-direction:column;gap:6px;",
                                                                        for (bi, b) in s.blocks.iter().take(12).enumerate() {
                                                                            div {
                                                                                key: "sfb-{si}-{bi}",
                                                                                style: if b.kind == "heading" { "font-weight:700;font-size:0.95rem;line-height:1.25;" } else { "font-size:0.78rem;line-height:1.3;" },
                                                                                "{b.text}"
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                                if !s.rows.is_empty() {
                                                                    div { class: "gdoc-inline-table-wrap gdoc-slide-table-wrap",
                                                                        table { class: "gdoc-sheet-table",
                                                                            tbody {
                                                                                for (ri, row) in s.rows.iter().enumerate() {
                                                                                    tr { key: "sltr-{si}-{ri}",
                                                                                        for (ci, cell) in row.iter().enumerate() {
                                                                                            td { key: "sltd-{si}-{ri}-{ci}", "{cell}" }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                                if !s.links.is_empty() {
                                                                    div { class: "gdoc-links-bar gdoc-slide-canvas-links",
                                                                        span { class: "gdoc-links-title", "Links" }
                                                                        for (li, href) in s.links.iter().enumerate() {
                                                                            a {
                                                                                key: "slnk-{si}-{li}",
                                                                                class: "gdoc-link-pill",
                                                                                href: "{href}",
                                                                                target: "_blank",
                                                                                rel: "noopener noreferrer",
                                                                                "{href}"
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    } else {
                                                        div { id: "gdoc-sl-{si + 1}", key: "sl-{si}", class: "gdoc-slide-card",
                                                            span { class: "gdoc-slide-num", "{s.title}" }
                                                            for (bi, blk) in s.blocks.iter().enumerate() {
                                                                if blk.kind == "heading" {
                                                                    h3 { key: "sb-{si}-{bi}", class: "gdoc-slide-title", "{blk.text}" }
                                                                } else {
                                                                    p { key: "sb-{si}-{bi}", class: "gdoc-slide-text", "{blk.text}" }
                                                                }
                                                            }
                                                            if s.blocks.is_empty() && s.images.is_empty() {
                                                                p { class: "gdoc-empty-note", "Image / graphic slide" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                },
                                _ => rsx! {},
                            }
                        }
                    } else if is_csv {
                        if let Some(res) = text_res() {
                            if res.binary {
                                div { class: "fs-quicklook-folder",
                                    Icon { kind: IconKind::File, size: 40 }
                                    p { "Binary file — no table preview available." }
                                }
                            } else {
                                {
                                    let rows = parse_delimited_rows(&res.content, csv_delim, 200);
                                    let headers = rows.first().cloned().unwrap_or_default();
                                    let body_rows: Vec<(usize, Vec<String>)> = rows
                                        .iter()
                                        .skip(1)
                                        .enumerate()
                                        .filter(|(_, r)| {
                                            find_q_lower.is_empty()
                                                || r.iter().any(|c| c.to_lowercase().contains(&find_q_lower))
                                        })
                                        .map(|(i, r)| (i + 2, r.clone()))
                                        .collect();
                                    rsx! {
                                        div { class: "gdoc-sheet-stage",
                                            if res.truncated {
                                                div { class: "fs-quicklook-truncated", "Preview capped at 256 KB / 200 rows." }
                                            }
                                            div { class: "gdoc-sheet-scroll",
                                                table { class: "gdoc-sheet-table",
                                                    if !headers.is_empty() {
                                                        thead {
                                                            tr {
                                                                th { class: "gdoc-row-num", "1" }
                                                                for (ci, h) in headers.iter().enumerate() {
                                                                    th { key: "csvh-{ci}", "{h}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    tbody {
                                                        for (rnum, row) in body_rows.iter() {
                                                            tr { key: "csvr-{rnum}",
                                                                td { class: "gdoc-row-num", "{rnum}" }
                                                                for (ci, cell) in row.iter().enumerate() {
                                                                    td { key: "csvc-{rnum}-{ci}", "{cell}" }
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
                    } else if is_legacy_office {
                        div { class: "fs-quicklook-folder",
                            span { class: "gdoc-format-badge lg {badge_cls}", "{badge_label}" }
                            p { "Legacy .{ext} binary format — open with an Office app for full layout." }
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
                    } else if entry.is_dir {
                        div { class: "fs-quicklook-folder",
                            Icon { kind: IconKind::Folder, size: 56 }
                            p { "Folder preview" }
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                onclick: move |_| on_open.call(entry_for_folder.clone()),
                                "Open folder"
                            }
                        }
                    } else {
                        match kind.as_str() {
                            "image" => rsx! {
                                div { class: "fs-quicklook-media is-full-photo",
                                    img {
                                        class: "fs-quicklook-image",
                                        src: "{raw_url}",
                                        alt: "{entry.name}",
                                        style: format!("transform: scale({:.2}); transform-origin: center center; transition: transform 0.16s ease;", zoom()),
                                    }
                                }
                            },
                            "video" => rsx! {
                                div { class: "fs-quicklook-media",
                                    video { class: "fs-quicklook-video", src: "{raw_url}", controls: true, preload: "metadata" }
                                }
                            },
                            "audio" => rsx! {
                                div { class: "fs-quicklook-media fs-quicklook-audio",
                                    Icon { kind: IconKind::Music, size: 48 }
                                    audio { class: "fs-quicklook-audio-player", src: "{raw_url}", controls: true, preload: "metadata" }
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
                                        div { class: "gdoc-paper-stage",
                                            div { class: "gdoc-paper-sheet fs-quicklook-markdown",
                                                if res.truncated {
                                                    div { class: "fs-quicklook-truncated", "Preview truncated to the first 256 KB." }
                                                }
                                                div { dangerous_inner_html: "{render_safe_markdown(&res.content)}" }
                                            }
                                        }
                                    } else {
                                        div { class: "gdoc-paper-stage",
                                            div { class: "gdoc-paper-sheet",
                                                if res.truncated {
                                                    div { class: "fs-quicklook-truncated", "Preview truncated to the first 256 KB." }
                                                }
                                                pre { class: "gdoc-plain-text", "{res.content}" }
                                            }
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

                // ---- Footer (only for non-Google-shell media/folders) ----
                if !use_google_shell {
                    div { class: "fs-quicklook-footer",
                        div { class: "fs-quicklook-meta",
                            span { "{size_label}" }
                            span { " - " }
                            span { "Modified {modified_label}" }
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
                                    onclick: move |_| on_open.call(entry_for_folder_footer.clone()),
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
}
