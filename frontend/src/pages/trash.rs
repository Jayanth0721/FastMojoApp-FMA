use std::collections::HashSet;

use dioxus::prelude::*;

use crate::api::types::{FsEntry, FsTrashItem, SystemTrashItem};
use crate::api::{use_api_client, ApiClient};
use crate::app::Route;
use crate::components::fs_quick_look::FsQuickLook;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

async fn reload_trash_lists(
    api: &ApiClient,
    mut items: Signal<Vec<FsTrashItem>>,
    mut total_bytes: Signal<u64>,
    mut system_items: Signal<Vec<SystemTrashItem>>,
    mut system_supported: Signal<bool>,
) {
    if let Ok(resp) = api.fs_trash_list().await {
        total_bytes.set(resp.total_bytes);
        items.set(resp.items);
    }
    match api.list_system_trash().await {
        Ok(sys) => {
            system_supported.set(sys.supported);
            system_items.set(sys.items);
        }
        Err(_) => {
            system_supported.set(false);
            system_items.set(Vec::new());
        }
    }
}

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

/// Convert an `FsTrashItem` into an `FsEntry` for use with `FsQuickLook`.
/// The trash `stored` path is used as the entry `path` so `fs_raw_url` can fetch it.
fn trash_item_to_entry(it: &FsTrashItem) -> FsEntry {
    let ext = it.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().to_string();
    FsEntry {
        id: it.stored.clone(),
        path: it.stored.clone(),
        name: it.name.clone(),
        is_dir: it.is_dir,
        is_symlink: false,
        size: it.size,
        child_count: 0,
        modified_ms: it.modified_ms,
        created_ms: 0,
        ext: ext.clone(),
        kind: item_kind(it).to_string(),
        mime: match ext.as_str() {
            "pdf" => "application/pdf",
            "docx" | "doc" | "odt" | "rtf" => "application/msword",
            "xlsx" | "xls" | "ods" | "csv" | "tsv" => "application/vnd.ms-excel",
            "pptx" | "ppt" | "odp" => "application/vnd.ms-powerpoint",
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "mp4" => "video/mp4",
            "mp3" => "audio/mpeg",
            "txt" | "md" => "text/plain",
            _ => "*/*",
        }
        .to_string(),
        hidden: false,
        readonly: false,
    }
}

#[component]
pub fn Trash() -> Element {
    let api = use_api_client();
    let nav = use_navigator();
    let mut toast = use_toast();

    let mut items = use_signal(Vec::<FsTrashItem>::new);
    let mut total_bytes = use_signal(|| 0u64);
    let mut system_items = use_signal(Vec::<SystemTrashItem>::new);
    let system_supported = use_signal(|| false);
    let mut loading = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut select_mode = use_signal(|| false);
    let mut selected = use_signal(HashSet::<String>::new);
    let mut confirm_empty = use_signal(|| false);
    let mut more_menu_open = use_signal(|| false);
    let mut props_open = use_signal(|| false);
    let mut quick_look = use_signal(|| None::<FsEntry>);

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
                    var tile = e.target && e.target.closest ? e.target.closest('.trash-tile:not(.trash-tile-system)') : null;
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
            reload_trash_lists(&api, items, total_bytes, system_items, system_supported).await;
            loading.set(false);
        });
    });

    let list = items();
    let count = list.len();
    let bytes = total_bytes();
    let sys_list = system_items();
    let sys_supported = system_supported();
    let sys_count = sys_list.len();
    let sys_bytes: u64 = sys_list.iter().map(|it| it.size).sum();
    let combined_count = count + sys_count;
    let combined_bytes = bytes.saturating_add(sys_bytes);
    let sel_count = selected.read().len();
    let is_selecting = select_mode();
    let all_selected = count > 0 && sel_count == count;

    rsx! {
        section {
            class: "trash-page",
            onclick: move |_| more_menu_open.set(false),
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
                                if combined_count == 1 {
                                    "1 item · {fmt_bytes(combined_bytes)}"
                                } else {
                                    "{combined_count} items · {fmt_bytes(combined_bytes)}"
                                }
                            }
                        }
                    }
                    div { class: "trash-topbar-right", style: "position: relative;",
                        button {
                            class: if more_menu_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                            r#type: "button",
                            aria_label: "More options",
                            onclick: move |e| {
                                e.stop_propagation();
                                more_menu_open.set(!more_menu_open());
                            },
                            Icon { kind: IconKind::MoreVertical, size: 19 }
                        }
                        if more_menu_open() {
                            div {
                                class: "lf-popover-menu",
                                role: "menu",
                                onclick: move |e| e.stop_propagation(),
                                if count > 0 {
                                    button {
                                        class: "lf-popover-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            more_menu_open.set(false);
                                            select_mode.set(true);
                                        },
                                        span { "Select" }
                                        Icon { kind: IconKind::Check, size: 16 }
                                    }
                                }
                                button {
                                    class: "lf-popover-item",
                                    r#type: "button",
                                    onclick: move |_| {
                                        more_menu_open.set(false);
                                        props_open.set(true);
                                    },
                                    span { "Properties" }
                                    Icon { kind: IconKind::InfoCircle, size: 16 }
                                }
                                div { class: "lf-popover-divider" }
                                button {
                                    class: "lf-popover-item",
                                    r#type: "button",
                                    disabled: busy(),
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            more_menu_open.set(false);
                                            let api = api.clone();
                                            spawn(async move {
                                                loading.set(true);
                                                reload_trash_lists(
                                                    &api,
                                                    items,
                                                    total_bytes,
                                                    system_items,
                                                    system_supported,
                                                )
                                                .await;
                                                loading.set(false);
                                            });
                                        }
                                    },
                                    span { "Refresh" }
                                    Icon { kind: IconKind::Refresh, size: 15 }
                                }
                            }
                        }
                    }
                }
            }

            if loading() {
                div { class: "empty-panel", style: "margin: 24px 12px;",
                    p { "Loading Trash…" }
                }
            } else if list.is_empty() && sys_list.is_empty() {
                div { class: "empty-panel", style: "margin: 24px 12px;",
                    Icon { kind: IconKind::Trash, size: 36 }
                    p { "Trash is empty." }
                }
            } else {
                if !list.is_empty() {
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
                            let it_owned = (*it).clone();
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
                                            let entry = trash_item_to_entry(&it_owned);
                                            quick_look.set(Some(entry));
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
                if sys_supported && !sys_list.is_empty() {
                    div { style: "display: flex; align-items: baseline; justify-content: space-between; padding: 18px 14px 8px;",
                        h2 { style: "margin: 0; font-size: 15px; font-weight: 700; color: #f5f5f7;", "On this device" }
                        span { style: "font-size: 12px; color: rgba(255,255,255,0.55);", "Android Recently deleted · tap to restore" }
                    }
                    div { class: "trash-grid",
                        for it in sys_list.iter() {
                            {
                                let sid = it.id.clone();
                                let name = it.name.clone();
                                let icon_k = match it.category.to_lowercase().as_str() {
                                    "video" => IconKind::Video,
                                    "audio" => IconKind::Music,
                                    _ => IconKind::Image,
                                };
                                let api_restore = api.clone();
                                rsx! {
                                    button {
                                        key: "sys-{sid}",
                                        class: "trash-tile trash-tile-system",
                                        r#type: "button",
                                        title: "{name}",
                                        disabled: busy(),
                                        onclick: move |_| {
                                            let api_r = api_restore.clone();
                                            let sid_c = sid.clone();
                                            busy.set(true);
                                            spawn(async move {
                                                match api_r.restore_system_trash(&sid_c).await {
                                                    Ok(res) if res.ok => {
                                                        if res.confirmation_required {
                                                            toast.info("Confirm restore in the system dialog");
                                                        } else {
                                                            toast.success("Restored from device Trash");
                                                        }
                                                        if let Ok(sys) = api_r.list_system_trash().await {
                                                            system_items.set(sys.items);
                                                        }
                                                    }
                                                    Ok(res) => toast.error(
                                                        res.error.unwrap_or_else(|| "Could not restore item".to_string()),
                                                    ),
                                                    Err(e) => toast.error(e),
                                                }
                                                busy.set(false);
                                            });
                                        },
                                        div { class: "trash-tile-fallback",
                                            Icon { kind: icon_k, size: 28 }
                                            span { class: "trash-tile-name", "{name}" }
                                        }
                                        span { class: "trash-days-pill", "Restore" }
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
                                span { "Delete ({sel_count})" }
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

            // Properties bottom sheet (category breakdown: count & size)
            if props_open() {
                {
                    let (mut img_c, mut img_b) = (0usize, 0u64);
                    let (mut vid_c, mut vid_b) = (0usize, 0u64);
                    let (mut aud_c, mut aud_b) = (0usize, 0u64);
                    let (mut dir_c, mut dir_b) = (0usize, 0u64);
                    let (mut oth_c, mut oth_b) = (0usize, 0u64);
                    for it in &list {
                        match item_kind(it) {
                            "image" => { img_c += 1; img_b = img_b.saturating_add(it.size); }
                            "video" => { vid_c += 1; vid_b = vid_b.saturating_add(it.size); }
                            "audio" => { aud_c += 1; aud_b = aud_b.saturating_add(it.size); }
                            "dir" => { dir_c += 1; dir_b = dir_b.saturating_add(it.size); }
                            _ => { oth_c += 1; oth_b = oth_b.saturating_add(it.size); }
                        }
                    }
                    rsx! {
                        div {
                            class: "fma-del-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            onclick: move |_| props_open.set(false),
                            div {
                                class: "fma-del-sheet",
                                onclick: move |e| e.stop_propagation(),
                                h3 { class: "fma-del-title", "Trash Properties" }
                                div { style: "display: flex; flex-direction: column; gap: 10px; margin-bottom: 20px; text-align: left;",
                                    div { class: "gv-info-row",
                                        span { "Photos" }
                                        span { "{img_c} · {fmt_bytes(img_b)}" }
                                    }
                                    div { class: "gv-info-row",
                                        span { "Videos" }
                                        span { "{vid_c} · {fmt_bytes(vid_b)}" }
                                    }
                                    div { class: "gv-info-row",
                                        span { "Audio" }
                                        span { "{aud_c} · {fmt_bytes(aud_b)}" }
                                    }
                                    div { class: "gv-info-row",
                                        span { "Folders" }
                                        span { "{dir_c} · {fmt_bytes(dir_b)}" }
                                    }
                                    div { class: "gv-info-row",
                                        span { "Other files" }
                                        span { "{oth_c} · {fmt_bytes(oth_b)}" }
                                    }
                                    div { style: "height: 1px; background: rgba(255,255,255,0.12); margin: 2px 0;" }
                                    div { class: "gv-info-row", style: "font-weight: 700; color: #fff;",
                                        span { "Total" }
                                        span { "{count} items · {fmt_bytes(bytes)}" }
                                    }
                                }
                                div { class: "fma-del-actions",
                                    button {
                                        class: "fma-del-btn is-cancel",
                                        r#type: "button",
                                        onclick: move |_| props_open.set(false),
                                        "Close"
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Frosted bottom-sheet confirmation to permanently delete selected items or empty Trash
            if confirm_empty() {
                {
                    let del_targets: Vec<String> = if is_selecting && sel_count > 0 {
                        selected.read().iter().cloned().collect()
                    } else {
                        Vec::new()
                    };
                    let deleting_subset = !del_targets.is_empty();
                    rsx! {
                        div {
                            class: "fma-del-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            onclick: move |_| confirm_empty.set(false),
                            div {
                                class: "fma-del-sheet",
                                onclick: move |e| e.stop_propagation(),
                                h3 { class: "fma-del-title",
                                    if deleting_subset {
                                        "Delete {del_targets.len()} item(s)?"
                                    } else {
                                        "Delete all items?"
                                    }
                                }
                                p { class: "fma-del-body",
                                    if deleting_subset {
                                        "Selected item(s) will be permanently deleted from this device. This cannot be undone."
                                    } else {
                                        "All {count} items in Trash ({fmt_bytes(bytes)}) will be permanently deleted from this device. This cannot be undone."
                                    }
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
                                            let del_targets = del_targets.clone();
                                            move |_| {
                                                confirm_empty.set(false);
                                                let api = api.clone();
                                                let del_targets = del_targets.clone();
                                                busy.set(true);
                                                spawn(async move {
                                                    let res = if !del_targets.is_empty() {
                                                        api.fs_trash_delete(&del_targets).await
                                                    } else {
                                                        api.fs_trash_empty().await
                                                    };
                                                    match res {
                                                        Ok(_) => {
                                                            if let Ok(resp) = api.fs_trash_list().await {
                                                                total_bytes.set(resp.total_bytes);
                                                                items.set(resp.items);
                                                            } else {
                                                                items.set(Vec::new());
                                                                total_bytes.set(0);
                                                            }
                                                            selected.write().clear();
                                                            select_mode.set(false);
                                                        }
                                                        Err(err) => toast.error(err),
                                                    }
                                                    busy.set(false);
                                                });
                                            }
                                        },
                                        if deleting_subset { "Delete" } else { "Delete all" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // ---- Quick Look preview overlay for trashed items ----
        if let Some(entry) = quick_look() {
            TrashPreview {
                entry: entry.clone(),
                items,
                total_bytes,
                quick_look,
            }
        }
    }
}

#[component]
fn TrashPreview(
    entry: FsEntry,
    items: Signal<Vec<FsTrashItem>>,
    total_bytes: Signal<u64>,
    quick_look: Signal<Option<FsEntry>>,
) -> Element {
    let mut quick_look = quick_look;
    let api = use_api_client();
    let toast = use_toast();
    let api_restore = api.clone();
    let api_delete = api.clone();
    let toast_restore = toast.clone();
    let toast_delete = toast.clone();
    let entry_path_restore = entry.path.clone();
    let entry_name_restore = entry.name.clone();
    let entry_path_delete = entry.path.clone();
    let entry_name_delete = entry.name.clone();

    rsx! {
        div {
            class: "modal-backdrop fs-quicklook-backdrop",
            onclick: move |_| quick_look.set(None),
            div {
                class: "fs-quicklook-dialog",
                onclick: move |e| e.stop_propagation(),
                FsQuickLook {
                    entry: entry.clone(),
                    on_close: move |_| quick_look.set(None),
                    on_open: move |opened_entry: FsEntry| {
                        quick_look.set(None);
                        let api_r = api.clone();
                        let path = opened_entry.path.clone();
                        let mut items_r = items;
                        let mut total_bytes_r = total_bytes;
                        spawn(async move {
                            let _ = api_r.fs_trash_restore(&path).await;
                            if let Ok(resp) = api_r.fs_trash_list().await {
                                total_bytes_r.set(resp.total_bytes);
                                items_r.set(resp.items);
                            }
                        });
                    },
                }
                // Trash-specific action bar (files only)
                if !entry.is_dir {
                    div {
                        style: "display: flex; gap: 10px; justify-content: center; padding: 16px; background: rgba(20,24,34,0.6); backdrop-filter: blur(8px); border-top: 1px solid rgba(255,255,255,0.08);",
                        button {
                            class: "btn-primary",
                            r#type: "button",
                            onclick: move |_| {
                                quick_look.set(None);
                                let api_r = api_restore.clone();
                                let mut items_r = items;
                                let mut total_bytes_r = total_bytes;
                                let mut toast_r = toast_restore.clone();
                                let path = entry_path_restore.clone();
                                let name = entry_name_restore.clone();
                                spawn(async move {
                                    if api_r.fs_trash_restore(&path).await.is_ok() {
                                        toast_r.success(format!("Restored “{name}”"));
                                        if let Ok(resp) = api_r.fs_trash_list().await {
                                            total_bytes_r.set(resp.total_bytes);
                                            items_r.set(resp.items);
                                        }
                                    } else {
                                        toast_r.error("Could not restore item");
                                    }
                                });
                            },
                            Icon { kind: IconKind::Refresh, size: 16 }
                            span { "Restore" }
                        }
                        button {
                            class: "btn-secondary is-danger",
                            r#type: "button",
                            onclick: move |_| {
                                quick_look.set(None);
                                let api_r = api_delete.clone();
                                let mut items_r = items;
                                let mut total_bytes_r = total_bytes;
                                let mut toast_r = toast_delete.clone();
                                let path = entry_path_delete.clone();
                                let name = entry_name_delete.clone();
                                spawn(async move {
                                    if api_r.fs_trash_delete(&[path]).await.is_ok() {
                                        toast_r.success(format!("Deleted “{name}”"));
                                        if let Ok(resp) = api_r.fs_trash_list().await {
                                            total_bytes_r.set(resp.total_bytes);
                                            items_r.set(resp.items);
                                        }
                                    } else {
                                        toast_r.error("Could not delete item");
                                    }
                                });
                            },
                            Icon { kind: IconKind::Trash, size: 16 }
                            span { "Delete" }
                        }
                    }
                }
            }
        }
    }
}
