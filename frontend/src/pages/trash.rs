use std::collections::HashSet;

use dioxus::prelude::*;

use crate::api::types::FsTrashItem;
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

fn days_remaining_label(modified_ms: u64) -> String {
    if modified_ms == 0 {
        return "60 days".to_string();
    }
    let now_ms = {
        #[cfg(target_arch = "wasm32")]
        {
            js_sys::Date::now()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64() * 1000.0)
                .unwrap_or(0.0)
        }
    };
    let elapsed_days = ((now_ms - modified_ms as f64).max(0.0) / 86_400_000.0).floor() as i64;
    let left = (60 - elapsed_days).max(0);
    if left == 1 {
        "1 day".to_string()
    } else {
        format!("{left} days")
    }
}

fn item_kind(it: &FsTrashItem) -> &'static str {
    if it.is_dir {
        return "dir";
    }
    let ext = it.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "avif" => "image",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "3gp" | "ts" => "video",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" => "audio",
        _ => "file",
    }
}

#[component]
pub fn Trash() -> Element {
    let api = use_api_client();
    let nav = use_navigator();
    let mut toast = use_toast();

    let mut items = use_signal(Vec::<FsTrashItem>::new);
    let mut total_bytes = use_signal(|| 0u64);
    let mut loading = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut select_mode = use_signal(|| false);
    let mut selected = use_signal(HashSet::<String>::new);
    let mut confirm_empty = use_signal(|| false);

    // One-time delegated long-press handler on Trash tiles to enter multi-select mode.
    use_effect(move || {
        let _ = document::eval(
            r#"(function(){
                if (window.__fma_trash_lp_bound) return;
                window.__fma_trash_lp_bound = true;
                var timer = null, startX = 0, startY = 0, activeTile = null, blockNext = false;
                function clear(){ if (timer) { clearTimeout(timer); timer = null; } activeTile = null; }
                document.addEventListener('pointerdown', function(e){
                    if (e.pointerType !== 'touch' && e.pointerType !== 'pen') return;
                    var tile = e.target && e.target.closest ? e.target.closest('.trash-tile') : null;
                    if (!tile) return;
                    clear();
                    activeTile = tile;
                    startX = e.clientX;
                    startY = e.clientY;
                    timer = setTimeout(function(){
                        if (!activeTile) return;
                        blockNext = true;
                        try { if (navigator.vibrate) navigator.vibrate(18); } catch(_){}
                        var ev = new CustomEvent('click', { bubbles: true, cancelable: true });
                        activeTile.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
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
            if let Ok(resp) = api.fs_trash_list().await {
                total_bytes.set(resp.total_bytes);
                items.set(resp.items);
            }
            loading.set(false);
        });
    });

    let list = items();
    let count = list.len();
    let bytes = total_bytes();
    let sel_count = selected.read().len();
    let is_selecting = select_mode();
    let all_selected = count > 0 && sel_count == count;

    rsx! {
        section { class: "trash-page",
            // Top bar: switches smoothly between Normal and Selection mode
            if is_selecting {
                header { class: "trash-topbar is-selecting",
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
                        if sel_count == 1 {
                            "1 item selected"
                        } else {
                            "{sel_count} items selected"
                        }
                    }
                    button {
                        class: "trash-pill-btn",
                        r#type: "button",
                        onclick: {
                            let all_keys: Vec<String> = list.iter().map(|i| i.stored.clone()).collect();
                            move |_| {
                                if all_selected {
                                    selected.write().clear();
                                } else {
                                    let mut s = selected.write();
                                    s.clear();
                                    for k in &all_keys {
                                        s.insert(k.clone());
                                    }
                                }
                            }
                        },
                        if all_selected { "Clear" } else { "Select all" }
                    }
                }
            } else {
                header { class: "trash-topbar",
                    div { class: "trash-topbar-left",
                        button {
                            class: "docs-circle-btn",
                            r#type: "button",
                            aria_label: "Back",
                            onclick: move |_| {
                                nav.replace(Route::Home {});
                            },
                            Icon { kind: IconKind::ChevronLeft, size: 20 }
                        }
                        div { class: "docs-title-block",
                            h1 { class: "trash-title", "Recently deleted" }
                            span { class: "docs-subtitle",
                                if count == 1 {
                                    "1 item · {fmt_bytes(bytes)}"
                                } else {
                                    "{count} items · {fmt_bytes(bytes)}"
                                }
                            }
                        }
                    }
                    div { class: "trash-topbar-right",
                        if count > 0 {
                            button {
                                class: "trash-pill-btn",
                                r#type: "button",
                                onclick: move |_| select_mode.set(true),
                                "Select"
                            }
                        }
                        button {
                            class: "docs-circle-btn",
                            r#type: "button",
                            aria_label: "Refresh",
                            disabled: busy(),
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let api = api.clone();
                                    spawn(async move {
                                        loading.set(true);
                                        if let Ok(resp) = api.fs_trash_list().await {
                                            total_bytes.set(resp.total_bytes);
                                            items.set(resp.items);
                                        }
                                        loading.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Refresh, size: 18 }
                        }
                    }
                }
            }

            if loading() {
                div { class: "empty-panel", style: "margin: 24px 12px;",
                    p { "Loading Trash…" }
                }
            } else if list.is_empty() {
                div { class: "empty-panel", style: "margin: 24px 12px;",
                    Icon { kind: IconKind::Trash, size: 36 }
                    p { "Trash is empty." }
                }
            } else {
                div { class: "trash-grid",
                    for it in list.iter() {
                        {
                            let stored = it.stored.clone();
                            let stored_click = stored.clone();
                            let stored_ctx = stored.clone();
                            let name = it.name.clone();
                            let kind = item_kind(it);
                            let days_lbl = days_remaining_label(it.modified_ms);
                            let is_sel = selected.read().contains(&stored);
                            let thumb_url = if matches!(kind, "image" | "video") {
                                api.fs_thumbnail_url(&stored, 240, it.modified_ms)
                            } else {
                                String::new()
                            };
                            let icon_k = match kind {
                                "dir" => IconKind::Folder,
                                "video" => IconKind::Video,
                                "audio" => IconKind::Music,
                                _ => IconKind::File,
                            };
                            rsx! {
                                button {
                                    key: "{stored}",
                                    class: if is_sel { "trash-tile is-selected" } else { "trash-tile" },
                                    r#type: "button",
                                    title: "{name}",
                                    oncontextmenu: move |e| {
                                        e.prevent_default();
                                        select_mode.set(true);
                                        selected.write().insert(stored_ctx.clone());
                                    },
                                    onclick: move |_| {
                                        if select_mode() {
                                            let mut s = selected.write();
                                            if !s.remove(&stored_click) {
                                                s.insert(stored_click.clone());
                                            }
                                        } else {
                                            select_mode.set(true);
                                            selected.write().insert(stored_click.clone());
                                        }
                                    },
                                    if !thumb_url.is_empty() {
                                        img {
                                            class: "trash-tile-img",
                                            src: "{thumb_url}",
                                            alt: "",
                                            loading: "lazy",
                                        }
                                    } else {
                                        div { class: "trash-tile-fallback",
                                            Icon { kind: icon_k, size: 28 }
                                            span { class: "trash-tile-name", "{name}" }
                                        }
                                    }
                                    span { class: "trash-days-pill", "{days_lbl}" }
                                    if is_selecting {
                                        span {
                                            class: if is_sel { "trash-check is-checked" } else { "trash-check" },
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

            // Floating bottom frosted pill bar
            if count > 0 {
                div { class: "trash-float-wrap",
                    if is_selecting && sel_count > 0 {
                        div { class: "trash-float-pill is-dual",
                            button {
                                class: "trash-float-btn",
                                r#type: "button",
                                disabled: busy(),
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        let targets: Vec<String> = selected.read().iter().cloned().collect();
                                        if targets.is_empty() {
                                            return;
                                        }
                                        let api = api.clone();
                                        busy.set(true);
                                        spawn(async move {
                                            let mut ok = 0usize;
                                            for st in &targets {
                                                if api.fs_trash_restore(st).await.is_ok() {
                                                    ok += 1;
                                                }
                                            }
                                            if let Ok(resp) = api.fs_trash_list().await {
                                                total_bytes.set(resp.total_bytes);
                                                items.set(resp.items);
                                            }
                                            selected.write().clear();
                                            select_mode.set(false);
                                            busy.set(false);
                                            if ok > 0 {
                                                toast.success(format!("Restored {ok} item(s)"));
                                            } else {
                                                toast.error("Could not restore selected items");
                                            }
                                        });
                                    }
                                },
                                Icon { kind: IconKind::Refresh, size: 20 }
                                span { "Restore" }
                            }
                            button {
                                class: "trash-float-btn is-danger",
                                r#type: "button",
                                disabled: busy(),
                                onclick: move |_| confirm_empty.set(true),
                                Icon { kind: IconKind::Trash, size: 20 }
                                span { "Delete all" }
                            }
                        }
                    } else {
                        div { class: "trash-float-pill",
                            button {
                                class: "trash-float-btn is-danger",
                                r#type: "button",
                                disabled: busy(),
                                onclick: move |_| confirm_empty.set(true),
                                Icon { kind: IconKind::Trash, size: 20 }
                                span { "Delete all" }
                            }
                        }
                    }
                }
            }

            // Frosted bottom-sheet confirmation to permanently empty Trash
            if confirm_empty() {
                div {
                    class: "fma-del-backdrop",
                    role: "dialog",
                    aria_modal: "true",
                    onclick: move |_| confirm_empty.set(false),
                    div {
                        class: "fma-del-sheet",
                        onclick: move |e| e.stop_propagation(),
                        h3 { class: "fma-del-title", "Delete all items?" }
                        p { class: "fma-del-body",
                            "All {count} items in Trash ({fmt_bytes(bytes)}) will be permanently deleted from this device. This cannot be undone."
                        }
                        div { class: "fma-del-actions",
                            button {
                                class: "fma-del-btn is-cancel",
                                r#type: "button",
                                onclick: move |_| confirm_empty.set(false),
                                "Cancel"
                            }
                            button {
                                class: "fma-del-btn is-delete",
                                r#type: "button",
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        confirm_empty.set(false);
                                        let api = api.clone();
                                        busy.set(true);
                                        spawn(async move {
                                            match api.fs_trash_empty().await {
                                                Ok(_) => {
                                                    toast.success("Trash emptied");
                                                    items.set(Vec::new());
                                                    total_bytes.set(0);
                                                    selected.write().clear();
                                                    select_mode.set(false);
                                                }
                                                Err(err) => toast.error(err),
                                            }
                                            busy.set(false);
                                        });
                                    }
                                },
                                "Delete all"
                            }
                        }
                    }
                }
            }
        }
    }
}
