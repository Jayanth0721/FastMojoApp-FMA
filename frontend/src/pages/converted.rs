use dioxus::prelude::*;

use crate::api::types::ConvertedFile;
use crate::api::use_api_client;
use crate::app::Route;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

fn fmt_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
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

fn file_icon_kind(name: &str) -> IconKind {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "avif" | "heic" => IconKind::Image,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => IconKind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => IconKind::Music,
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => IconKind::Archive,
        _ => IconKind::File,
    }
}

#[component]
pub fn Converted() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut files = use_signal(Vec::<ConvertedFile>::new);
    let mut loading = use_signal(|| true);
    let mut query = use_signal(String::new);
    let mut preview = use_signal(|| Option::<(String, String, u64)>::None);
    let mut select_mode = use_signal(|| false);
    let mut selected = use_signal(std::collections::HashSet::<String>::new);
    let mut confirm_delete = use_signal(|| false);

    // One-time delegated long-press handler on Converted items.
    use_effect(move || {
        let _ = document::eval(
            r#"(function(){
                if (window.__fma_conv_lp_bound) return;
                window.__fma_conv_lp_bound = true;
                var timer = null, startX = 0, startY = 0, activeEl = null, blockNext = false;
                function clear(){ if (timer) { clearTimeout(timer); timer = null; } activeEl = null; }
                document.addEventListener('pointerdown', function(e){
                    if (e.pointerType !== 'touch' && e.pointerType !== 'pen') return;
                    var el = e.target && e.target.closest ? e.target.closest('.conv-sel-item') : null;
                    if (!el) return;
                    clear();
                    activeEl = el;
                    startX = e.clientX;
                    startY = e.clientY;
                    timer = setTimeout(function(){
                        if (!activeEl) return;
                        blockNext = true;
                        try { if (navigator.vibrate) navigator.vibrate(18); } catch(_){}
                        activeEl.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
                    }, 420);
                }, { passive: true });
                document.addEventListener('pointermove', function(e){
                    if (!timer) return;
                    if (Math.abs(e.clientX - startX) > 10 || Math.abs(e.clientY - startY) > 10) clear();
                }, { passive: true });
                document.addEventListener('pointerup', clear, { passive: true });
                document.addEventListener('pointercancel', function(){ clear(); blockNext = false; }, { passive: true });
                document.addEventListener('click', function(e){
                    if (blockNext) { blockNext = false; e.stopPropagation(); e.preventDefault(); }
                }, true);
            })();"#,
        );
    });

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            loading.set(true);
            if let Ok(resp) = api.list_converted().await {
                files.set(resp.files);
            }
            loading.set(false);
        });
    });

    let q_low = query().trim().to_ascii_lowercase();
    let all_files = files();
    let filtered: Vec<ConvertedFile> = if q_low.is_empty() {
        all_files.clone()
    } else {
        all_files
            .iter()
            .filter(|f| f.filename.to_ascii_lowercase().contains(&q_low))
            .cloned()
            .collect()
    };
    let total_count = filtered.len();
    let total_bytes: u64 = filtered.iter().map(|f| f.size).sum();
    let zip_url = api.convert_batch_zip_url();

    rsx! {
        section { class: "tutorial-workspace",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    div { class: "fs-title-inline",
                        h1 { "Converted Files" }
                        span { class: "fs-title-count",
                            if total_count == 1 {
                                "1 item · {fmt_bytes(total_bytes)}"
                            } else {
                                "{total_count} items · {fmt_bytes(total_bytes)}"
                            }
                        }
                    }
                    p { "All files created with the converter. Tap any file to preview." }
                }
                div { class: "workspace-hero-actions",
                    Link {
                        class: "btn-primary",
                        to: Route::Convert {},
                        Icon { kind: IconKind::Convert, size: 16 }
                        span { "New Conversion" }
                    }
                    if !all_files.is_empty() {
                        a {
                            class: "btn-secondary",
                            href: "{zip_url}",
                            download: "FastMojo_Batch_Converted.zip",
                            title: "Download all as ZIP",
                            Icon { kind: IconKind::Archive, size: 16 }
                            span { "ZIP All" }
                        }
                    }
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        title: "Refresh",
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                let api = api.clone();
                                spawn(async move {
                                    loading.set(true);
                                    if let Ok(resp) = api.list_converted().await {
                                        files.set(resp.files);
                                    }
                                    loading.set(false);
                                });
                            }
                        },
                        Icon { kind: IconKind::Refresh, size: 16 }
                        span { "Refresh" }
                    }
                }
            }

            div { class: "tool-panel", style: "gap: 12px;",
                div { style: "display: flex; align-items: center; gap: 8px; padding: 8px 12px; border-radius: 10px; border: 1px solid var(--border-subtle); background: rgba(255,255,255,0.03);",
                    Icon { kind: IconKind::Search, size: 16 }
                    input {
                        style: "flex: 1; min-width: 0; border: none; outline: none; background: transparent; color: var(--text-primary); font-size: 0.92rem;",
                        placeholder: "Search converted files…",
                        value: "{query}",
                        oninput: move |e| query.set(e.value()),
                    }
                    if !query().is_empty() {
                        button {
                            class: "icon-button sm",
                            r#type: "button",
                            onclick: move |_| query.set(String::new()),
                            Icon { kind: IconKind::Close, size: 14 }
                        }
                    }
                }

                if loading() {
                    div { class: "empty-panel",
                        p { "Loading converted files…" }
                    }
                } else if filtered.is_empty() {
                    div { class: "empty-panel",
                        Icon { kind: IconKind::File, size: 32 }
                        p {
                            if all_files.is_empty() {
                                "No converted files yet."
                            } else {
                                "No converted files match your search."
                            }
                        }
                    }
                } else {
                    div { class: "history-list",
                        for item in filtered {
                            {
                                let fname = item.filename.clone();
                                let fname_del = fname.clone();
                                let dl_url = api.convert_download_url(&fname);
                                let size_str = fmt_bytes(item.size);
                                let icon_k = file_icon_kind(&fname);
                                let pf_name = fname.clone();
                                let pf_url = dl_url.clone();
                                let pf_size = item.size;
                                let fn_sel = fname.clone();
                                let fn_ctx = fname.clone();
                                let is_sel = selected.read().contains(&fname);
                                let is_sm = select_mode();
                                rsx! {
                                    div {
                                        key: "{fname}",
                                        class: if is_sel { "history-item conv-sel-item is-selected" } else { "history-item conv-sel-item" },
                                        style: "position: relative;",
                                        oncontextmenu: move |e| {
                                            e.prevent_default();
                                            select_mode.set(true);
                                            selected.write().insert(fn_ctx.clone());
                                        },
                                        div {
                                            class: "history-info",
                                            style: "cursor: pointer; min-width: 0; flex: 1;",
                                            role: "button",
                                            tabindex: "0",
                                            onclick: move |_| {
                                                if select_mode() {
                                                    let mut s = selected.write();
                                                    if !s.remove(&fn_sel) {
                                                        s.insert(fn_sel.clone());
                                                    }
                                                    return;
                                                }
                                                preview.set(Some((pf_name.clone(), pf_url.clone(), pf_size)));
                                            },
                                            Icon { kind: icon_k, size: 18 }
                                            div { style: "min-width: 0; overflow: hidden;",
                                                div { class: "history-name", title: "{fname}", "{fname}" }
                                                div { class: "history-meta", "{size_str}" }
                                            }
                                        }
                                        div { class: "history-actions", style: "flex-shrink: 0;",
                                            a {
                                                class: "icon-button sm",
                                                href: "{dl_url}",
                                                download: "{fname}",
                                                title: "Download",
                                                Icon { kind: IconKind::Download, size: 15 }
                                            }
                                            button {
                                                class: "icon-button sm danger",
                                                r#type: "button",
                                                title: "Delete",
                                                onclick: {
                                                    let api = api.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let target = fname_del.clone();
                                                        spawn(async move {
                                                            match api.delete_converted(&target).await {
                                                                Ok(_) => {
                                                                    toast.success(format!("Removed {target}"));
                                                                    if let Ok(resp) = api.list_converted().await {
                                                                        files.set(resp.files);
                                                                    }
                                                                }
                                                                Err(err) => toast.error(err),
                                                            }
                                                        });
                                                    }
                                                },
                                                Icon { kind: IconKind::Trash, size: 15 }
                                            }
                                            if is_sm {
                                                span {
                                                    class: if is_sel { "fs-row-check is-checked" } else { "fs-row-check" },
                                                    style: "position: static; transform: none;",
                                                    if is_sel {
                                                        Icon { kind: IconKind::Check, size: 13 }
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

            if select_mode() {
                div { class: "fs-mob-sel-top",
                    button {
                        class: "trash-pill-btn",
                        r#type: "button",
                        onclick: move |_| {
                            select_mode.set(false);
                            selected.write().clear();
                        },
                        "Cancel"
                    }
                    span { class: "trash-sel-count",
                        if selected.read().len() == 1 {
                            "1 selected"
                        } else {
                            "{selected.read().len()} selected"
                        }
                    }
                    button {
                        class: "trash-pill-btn",
                        r#type: "button",
                        onclick: {
                            let all_names: Vec<String> = all_files.iter().map(|f| f.filename.clone()).collect();
                            move |_| {
                                let cur_len = selected.read().len();
                                let mut s = selected.write();
                                if !all_names.is_empty() && cur_len == all_names.len() {
                                    s.clear();
                                } else {
                                    s.clear();
                                    for n in &all_names {
                                        s.insert(n.clone());
                                    }
                                }
                            }
                        },
                        if !all_files.is_empty() && selected.read().len() == all_files.len() {
                            "Clear"
                        } else {
                            "Select all"
                        }
                    }
                }
            }
            if select_mode() && !selected.read().is_empty() {
                div { class: "trash-float-wrap",
                    div { class: "trash-float-pill",
                        button {
                            class: "trash-float-btn is-danger",
                            r#type: "button",
                            onclick: move |_| confirm_delete.set(true),
                            Icon { kind: IconKind::Trash, size: 20 }
                            span { "Delete ({selected.read().len()})" }
                        }
                    }
                }
            }
            if confirm_delete() {
                div {
                    class: "fma-del-backdrop",
                    role: "dialog",
                    aria_modal: "true",
                    onclick: move |_| confirm_delete.set(false),
                    div {
                        class: "fma-del-sheet",
                        onclick: move |e| e.stop_propagation(),
                        h3 { class: "fma-del-title",
                            "Delete {selected.read().len()} file(s)?"
                        }
                        p { class: "fma-del-body",
                            "Selected converted files will be permanently removed from this device."
                        }
                        div { class: "fma-del-actions",
                            button {
                                class: "fma-del-btn is-cancel",
                                r#type: "button",
                                onclick: move |_| confirm_delete.set(false),
                                "Cancel"
                            }
                            button {
                                class: "fma-del-btn is-delete",
                                r#type: "button",
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        confirm_delete.set(false);
                                        let targets: Vec<String> = selected.read().iter().cloned().collect();
                                        let api = api.clone();
                                        spawn(async move {
                                            for t in &targets {
                                                if let Err(err) = api.delete_converted(t).await {
                                                    toast.error(err);
                                                }
                                            }
                                            if let Ok(resp) = api.list_converted().await {
                                                files.set(resp.files);
                                            }
                                            selected.write().clear();
                                            select_mode.set(false);
                                        });
                                    }
                                },
                                "Delete"
                            }
                        }
                    }
                }
            }

            if let Some((pv_name, pv_url, pv_size)) = preview() {
                {
                    let ext = pv_name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                    let is_img = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "avif" | "heic");
                    let is_vid = matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi" | "m4v");
                    let is_aud = matches!(ext.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus");
                    let is_pdf = ext == "pdf";
                    let pv_sz = fmt_bytes(pv_size);
                    rsx! {
                        div {
                            class: "modal-backdrop gdoc-backdrop is-fullscreen",
                            role: "dialog",
                            aria_modal: "true",
                            onclick: move |_| preview.set(None),
                            div {
                                class: "gdoc-shell is-fullscreen",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "gdoc-topbar",
                                    button {
                                        class: "gdoc-icon-btn",
                                        r#type: "button",
                                        aria_label: "Close preview",
                                        onclick: move |_| preview.set(None),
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
                                    } else if is_pdf {
                                        {
                                            let sep = if pv_url.contains('?') { "&" } else { "?" };
                                            let pv_inline_url = format!("{pv_url}{sep}inline=1");
                                            rsx! {
                                                div { class: "fs-quicklook-media is-full-photo", style: "width:100%;height:100%;padding:0;",
                                                    iframe {
                                                        src: "{pv_inline_url}",
                                                        title: "{pv_name}",
                                                        style: "width:100%;height:100%;border:none;background:#fff;",
                                                    }
                                                }
                                            }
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
