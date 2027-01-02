use std::collections::HashSet;

use dioxus::prelude::*;

use crate::api::types::{
    CleanerDuplicatesResponse, CleanerJunkSummary, CleanerLeftoversResponse, CleanerScanResponse,
    FsRoot,
};
use crate::api::{use_api_client, ApiClient};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::{use_toast, ToastState};

const SCAN_LIMIT: usize = 60;

fn friendly_scan_label(path: &str, name: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed == "/storage/emulated/0" || name.trim() == "0" && trimmed.contains("emulated") {
        "Internal Storage".to_string()
    } else if !name.trim().is_empty() {
        name.to_string()
    } else {
        path.to_string()
    }
}

fn fmt_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    #[cfg(target_arch = "wasm32")]
    let base: f64 = {
        let ua = web_sys::window()
            .and_then(|w| w.navigator().user_agent().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ua.contains("android") {
            1000.0
        } else {
            1024.0
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let base: f64 = 1024.0;
    let b = bytes as f64;
    if b < base {
        format!("{bytes} B")
    } else if b < base * base {
        format!("{:.1} KB", b / base)
    } else if b < base * base * base {
        format!("{:.1} MB", b / (base * base))
    } else if b < base * base * base * base {
        format!("{:.2} GB", b / (base * base * base))
    } else {
        format!("{:.2} TB", b / (base * base * base * base))
    }
}

fn junk_counts(summary: &CleanerJunkSummary, key: &str) -> (usize, u64) {
    match key {
        "apk" => (summary.apk.count, summary.apk.bytes),
        "installers" => (summary.installers.count, summary.installers.bytes),
        "archives" => (summary.archives.count, summary.archives.bytes),
        "temp" => (summary.temp.count, summary.temp.bytes),
        "screen_recordings" => (
            summary.screen_recordings.count,
            summary.screen_recordings.bytes,
        ),
        _ => (0, 0),
    }
}

fn junk_total(summary: &CleanerJunkSummary) -> u64 {
    ["apk", "installers", "archives", "temp", "screen_recordings"]
        .iter()
        .map(|k| junk_counts(summary, k).1)
        .sum()
}

fn junk_label(key: &str) -> &'static str {
    match key {
        "apk" => "APK bundles",
        "installers" => "Installers",
        "archives" => "Archives",
        "temp" => "Temp & logs",
        "screen_recordings" => "Screen recordings",
        _ => "Other",
    }
}

fn file_icon(kind: &str, ext: &str) -> IconKind {
    match kind {
        "video" => IconKind::Video,
        "audio" => IconKind::Music,
        "image" => IconKind::Image,
        "archive" => IconKind::Archive,
        "pdf" => IconKind::File,
        _ if matches!(ext, "apk" | "xapk" | "apks" | "exe" | "msi" | "dmg" | "pkg") => {
            IconKind::Download
        }
        _ => IconKind::File,
    }
}

fn parent_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(0) => trimmed[..1].to_string(),
        Some(idx) => trimmed[..idx].to_string(),
        None => String::new(),
    }
}

fn file_name_of(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_string()
}

fn toggle_selected(path: &str, mut selected: Signal<HashSet<String>>) {
    let mut set = selected.write();
    if !set.remove(path) {
        set.insert(path.to_string());
    }
}

async fn run_scan(
    api: ApiClient,
    path: String,
    hidden: bool,
    mut scan: Signal<Option<CleanerScanResponse>>,
    mut scanning: Signal<bool>,
    mut selected: Signal<HashSet<String>>,
    mut duplicates: Signal<Option<CleanerDuplicatesResponse>>,
    mut toast: ToastState,
) {
    if path.trim().is_empty() {
        return;
    }
    scanning.set(true);
    selected.write().clear();
    duplicates.set(None);
    match api.cleaner_scan(&path, SCAN_LIMIT, hidden).await {
        Ok(res) => scan.set(Some(res)),
        Err(e) => toast.error(e),
    }
    scanning.set(false);
}

async fn run_duplicates(
    api: ApiClient,
    path: String,
    min_size: u64,
    hidden: bool,
    mut duplicates: Signal<Option<CleanerDuplicatesResponse>>,
    mut dup_loading: Signal<bool>,
    mut toast: ToastState,
) {
    if path.trim().is_empty() {
        return;
    }
    dup_loading.set(true);
    match api.cleaner_duplicates(&path, min_size, hidden).await {
        Ok(res) => duplicates.set(Some(res)),
        Err(e) => toast.error(e),
    }
    dup_loading.set(false);
}

async fn run_leftovers(
    api: ApiClient,
    mut leftovers: Signal<Option<CleanerLeftoversResponse>>,
    mut leftovers_loading: Signal<bool>,
    mut toast: ToastState,
) {
    leftovers_loading.set(true);
    match api.cleaner_leftovers().await {
        Ok(res) => leftovers.set(Some(res)),
        Err(e) => toast.error(e),
    }
    leftovers_loading.set(false);
}

async fn init_cleaner(
    api: ApiClient,
    mut roots: Signal<Vec<FsRoot>>,
    mut current_path: Signal<String>,
    scan: Signal<Option<CleanerScanResponse>>,
    scanning: Signal<bool>,
    selected: Signal<HashSet<String>>,
    duplicates: Signal<Option<CleanerDuplicatesResponse>>,
    mut toast: ToastState,
) {
    match api.fs_roots().await {
        Ok(res) => {
            let list: Vec<FsRoot> = res
                .roots
                .into_iter()
                .filter(|r| !r.path.to_ascii_lowercase().starts_with("nas://"))
                .collect();
            let default_is_local = !res.default_path.trim().is_empty()
                && !res.default_path.to_ascii_lowercase().starts_with("nas://");
            let initial = if default_is_local {
                res.default_path
            } else {
                list.first().map(|r| r.path.clone()).unwrap_or_default()
            };
            roots.set(list);
            current_path.set(initial.clone());
            if !initial.is_empty() {
                run_scan(
                    api,
                    initial,
                    false,
                    scan,
                    scanning,
                    selected,
                    duplicates,
                    toast,
                )
                .await;
            }
        }
        Err(e) => toast.error(e),
    }
}

#[allow(clippy::too_many_arguments)]
async fn delete_paths_async(
    api: ApiClient,
    paths: Vec<String>,
    hidden: bool,
    dup_min: u64,
    current_path: String,
    mut selected: Signal<HashSet<String>>,
    mut confirm_trash: Signal<bool>,
    mut deleting: Signal<bool>,
    mut scan: Signal<Option<CleanerScanResponse>>,
    mut scanning: Signal<bool>,
    mut duplicates: Signal<Option<CleanerDuplicatesResponse>>,
    mut dup_loading: Signal<bool>,
    mut toast: ToastState,
) {
    if paths.is_empty() {
        confirm_trash.set(false);
        return;
    }
    deleting.set(true);
    match api.fs_delete(&paths, true).await {
        Ok(res) => {
            let n = if res.count > 0 { res.count } else { paths.len() };
            toast.success(format!("Moved {n} item(s) to Trash"));
            selected.write().clear();
            confirm_trash.set(false);
            let api_scan = api.clone();
            scanning.set(true);
            match api_scan
                .cleaner_scan(&current_path, SCAN_LIMIT, hidden)
                .await
            {
                Ok(res) => scan.set(Some(res)),
                Err(e) => toast.error(e),
            }
            scanning.set(false);
            if duplicates().is_some() {
                dup_loading.set(true);
                match api.cleaner_duplicates(&current_path, dup_min, hidden).await {
                    Ok(d) => duplicates.set(Some(d)),
                    Err(e) => toast.error(e),
                }
                dup_loading.set(false);
            }
        }
        Err(e) => {
            toast.error(e);
            confirm_trash.set(false);
        }
    }
    deleting.set(false);
}

async fn delete_leftovers_async(
    api: ApiClient,
    paths: Vec<String>,
    mut leftover_selected: Signal<HashSet<String>>,
    mut confirm_trash: Signal<bool>,
    mut deleting: Signal<bool>,
    mut leftovers: Signal<Option<CleanerLeftoversResponse>>,
    mut leftovers_loading: Signal<bool>,
    mut toast: ToastState,
) {
    if paths.is_empty() {
        confirm_trash.set(false);
        return;
    }
    deleting.set(true);
    match api.cleaner_leftovers_delete(&paths).await {
        Ok(res) => {
            let n = if res.count > 0 { res.count } else { paths.len() };
            toast.success(format!("Moved {n} leftover item(s) to Trash"));
            leftover_selected.write().clear();
            confirm_trash.set(false);
            leftovers_loading.set(true);
            match api.cleaner_leftovers().await {
                Ok(res) => leftovers.set(Some(res)),
                Err(e) => toast.error(e),
            }
            leftovers_loading.set(false);
        }
        Err(e) => {
            toast.error(e);
            confirm_trash.set(false);
        }
    }
    deleting.set(false);
}

/// Isometric blueprint disk-cleanup icon (HDD drive + angled broom + cyan sparkles).
pub fn cleanup_iso_icon(size: u32) -> Element {
    rsx! {
        svg {
            view_box: "0 0 64 64",
            width: "{size}",
            height: "{size}",
            fill: "none",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            // Isometric drive plinth (bottom + left/right bevels)
            polygon { points: "6,38 30,52 54,38 30,24", fill: "#0e1522", stroke: "#94a3b8", stroke_width: "1.6" }
            polygon { points: "6,38 30,52 30,58 6,44", fill: "#090d14", stroke: "#64748b", stroke_width: "1.5" }
            polygon { points: "30,52 54,38 54,44 30,58", fill: "#0b111c", stroke: "#94a3b8", stroke_width: "1.5" }
            // Drive top recessed deck
            polygon { points: "11,38 30,49 49,38 30,27", fill: "#132035", stroke: "#475569", stroke_width: "1.2" }
            // Drive front status LEDs
            circle { cx: "13", cy: "44", r: "1.3", fill: "#38bdf8" }
            circle { cx: "18", cy: "47", r: "1.1", fill: "#34d399" }
            // Isometric platter ellipse + inner spindle
            ellipse { cx: "28", cy: "37", rx: "11", ry: "6.4", fill: "#0b1220", stroke: "#f8fafc", stroke_width: "1.5" }
            ellipse { cx: "28", cy: "37", rx: "3.6", ry: "2.1", fill: "#0e1726", stroke: "#38bdf8", stroke_width: "1.4" }
            // Sweeping broom handle (angled from top-right)
            line { x1: "53", y1: "6", x2: "41", y2: "26", stroke: "#f8fafc", stroke_width: "2.6" }
            // Broom ferrule collar
            polygon { points: "37,24 45,28.5 43,32 35,27.5", fill: "#0e1522", stroke: "#38bdf8", stroke_width: "1.5" }
            // Broom bristle head
            polygon { points: "35,27.5 43,32 39,40 27,34", fill: "#16243a", stroke: "#38bdf8", stroke_width: "1.6" }
            line { x1: "32", y1: "36.5", x2: "36.5", y2: "28.5", stroke: "#7dd3fc", stroke_width: "1.1" }
            line { x1: "35.5", y1: "38.2", x2: "40", y2: "30.2", stroke: "#7dd3fc", stroke_width: "1.1" }
            // Clean sparkle accents
            path { d: "M16 20 L17.3 23.2 L20.5 24.5 L17.3 25.8 L16 29 L14.7 25.8 L11.5 24.5 L14.7 23.2 Z", fill: "#38bdf8", stroke: "none" }
            circle { cx: "24", cy: "17", r: "1.6", fill: "#7dd3fc" }
            circle { cx: "11", cy: "31", r: "1.2", fill: "#38bdf8" }
        }
    }
}

#[component]
pub fn CleanUp() -> Element {
    let api = use_api_client();
    let toast = use_toast();

    let roots = use_signal(Vec::<FsRoot>::new);
    let mut current_path = use_signal(String::new);
    let scan = use_signal(|| Option::<CleanerScanResponse>::None);
    let scanning = use_signal(|| false);
    let mut tab = use_signal(|| "folders".to_string());
    let mut include_hidden = use_signal(|| false);
    let mut dup_min_size = use_signal(|| 1024u64 * 1024u64);
    let duplicates = use_signal(|| Option::<CleanerDuplicatesResponse>::None);
    let dup_loading = use_signal(|| false);
    let leftovers = use_signal(|| Option::<CleanerLeftoversResponse>::None);
    let leftovers_loading = use_signal(|| false);
    let mut selected = use_signal(HashSet::<String>::new);
    let mut leftover_selected = use_signal(HashSet::<String>::new);
    let mut confirm_trash = use_signal(|| false);
    let deleting = use_signal(|| false);
    let mut initialized = use_signal(|| false);

    let api_init = api.clone();
    use_effect(move || {
        if initialized() {
            return;
        }
        initialized.set(true);
        let api = api_init.clone();
        spawn(async move {
            init_cleaner(
                api,
                roots,
                current_path,
                scan,
                scanning,
                selected,
                duplicates,
                toast,
            )
            .await;
        });
    });

    let roots_list = roots();
    let current_scan = scan();
    let dup_data = duplicates();
    let leftovers_data = leftovers();
    let cur_path = current_path();
    let active_tab = tab();
    let on_leftovers_tab = active_tab == "leftovers";
    let hidden_now = include_hidden();
    let scanning_now = scanning();
    let dup_loading_now = dup_loading();
    let leftovers_loading_now = leftovers_loading();
    let deleting_now = deleting();
    let sel_count = if on_leftovers_tab {
        leftover_selected.read().len()
    } else {
        selected.read().len()
    };
    let min_size_now = dup_min_size();
    let root_known = roots_list.iter().any(|r| r.path == cur_path);
    let api_rescan = api.clone();
    let api_leftovers_rescan = api.clone();
    let api_root = api.clone();
    let api_hidden = api.clone();
    let api_dup_min = api.clone();
    let api_dup_btn = api.clone();
    let api_trash = api.clone();
    let api_leftover_trash = api.clone();

    rsx! {
        section { class: "cleaner-page",
            div { class: "page-header-bar cleaner-header",
                div { class: "page-header-left", style: "display: flex; align-items: center; gap: 14px;",
                    div {
                        style: "width: 58px; height: 58px; border-radius: 15px; display: flex; align-items: center; justify-content: center; background: var(--bg-surface-elevated); border: 1px solid var(--border-strong); flex-shrink: 0;",
                        { cleanup_iso_icon(46) }
                    }
                    div {
                        h1 { "CleanUP" }
                        p { "Space analyzer - find large folders, big files, junk and duplicates. Review before moving to Trash." }
                    }
                }
                div { class: "workspace-hero-actions",
                    button {
                        class: "btn-primary cleaner-rescan-btn",
                        r#type: "button",
                        disabled: if on_leftovers_tab {
                            leftovers_loading_now
                        } else {
                            scanning_now || cur_path.trim().is_empty()
                        },
                        onclick: move |_| {
                            if on_leftovers_tab {
                                let api = api_leftovers_rescan.clone();
                                spawn(async move {
                                    run_leftovers(api, leftovers, leftovers_loading, toast).await;
                                });
                                return;
                            }
                            let p = current_path();
                            if p.trim().is_empty() {
                                return;
                            }
                            let api = api_rescan.clone();
                            spawn(async move {
                                run_scan(
                                    api,
                                    p,
                                    include_hidden(),
                                    scan,
                                    scanning,
                                    selected,
                                    duplicates,
                                    toast,
                                )
                                .await;
                            });
                        },
                        Icon { kind: IconKind::Refresh, size: 15 }
                        span { if on_leftovers_tab && leftovers_loading_now { "Scanning." } else if scanning_now { "Scanning." } else { "Rescan" } }
                    }
                }
            }

            div { class: "cleaner-root-bar",
                div { class: "cleaner-root-select-wrap",
                    Icon { kind: IconKind::Folder, size: 16 }
                    select {
                        class: "cleaner-select",
                        value: "{cur_path}",
                        disabled: scanning_now,
                        aria_label: "Folder to scan",
                        onchange: move |evt| {
                            let p = evt.value();
                            current_path.set(p.clone());
                            let api = api_root.clone();
                            spawn(async move {
                                run_scan(
                                    api,
                                    p,
                                    include_hidden(),
                                    scan,
                                    scanning,
                                    selected,
                                    duplicates,
                                    toast,
                                )
                                .await;
                            });
                        },
                        if !cur_path.is_empty() && !root_known {
                            option { value: "{cur_path}", "{cur_path}" }
                        }
                        for r in roots_list.iter() {
                            option {
                                key: "{r.id}",
                                value: "{r.path}",
                                "{r.name}  {r.path}"
                            }
                        }
                    }
                }
                label { class: "cleaner-hidden-toggle",
                    input {
                        r#type: "checkbox",
                        checked: hidden_now,
                        onchange: move |evt| {
                            let checked = evt.checked();
                            include_hidden.set(checked);
                            let p = current_path();
                            if p.trim().is_empty() {
                                return;
                            }
                            let api = api_hidden.clone();
                            spawn(async move {
                                run_scan(
                                    api,
                                    p,
                                    checked,
                                    scan,
                                    scanning,
                                    selected,
                                    duplicates,
                                    toast,
                                )
                                .await;
                            });
                        },
                    }
                    span { "Include hidden files" }
                }
            }

            if scanning_now && current_scan.is_none() {
                div { class: "empty-panel", style: "margin: 24px 0;",
                    p { "Scanning folder." }
                }
            } else if let Some(ref sc) = current_scan {
                div { class: "cleaner-summary-grid",
                    div { class: "cleaner-stat-card",
                        span { class: "cleaner-stat-label", "Scanned size" }
                        strong { class: "cleaner-stat-value", "{fmt_bytes(sc.total_bytes)}" }
                        span { class: "cleaner-stat-sub", "{friendly_scan_label(&sc.path, &sc.name)} · accessible files" }
                    }
                    div { class: "cleaner-stat-card",
                        span { class: "cleaner-stat-label", "Files" }
                        strong { class: "cleaner-stat-value", "{sc.file_count}" }
                        span { class: "cleaner-stat-sub", "{sc.dir_count} folders" }
                    }
                    div { class: "cleaner-stat-card",
                        span { class: "cleaner-stat-label", "Junk candidates" }
                        strong { class: "cleaner-stat-value", "{fmt_bytes(junk_total(&sc.junk))}" }
                        span { class: "cleaner-stat-sub", "review before deleting" }
                    }
                    div { class: "cleaner-stat-card",
                        span { class: "cleaner-stat-label", "Scan time" }
                        strong { class: "cleaner-stat-value", "{sc.scan_ms} ms" }
                        span { class: "cleaner-stat-sub", "{sc.scanned_entries} entries scanned" }
                    }
                }

                if sc.truncated {
                    div { class: "cleaner-notice",
                        Icon { kind: IconKind::Alert, size: 15 }
                        span { "Large folder - scan stopped at the entry limit. Open a smaller folder for a complete report." }
                    }
                }

                div { class: "cleaner-tabs",
                    for (id, label) in [
                        ("folders", "Folders"),
                        ("files", "Large files"),
                        ("duplicates", "Duplicates"),
                        ("junk", "Junk"),
                        ("leftovers", "Leftovers"),
                    ] {
                        {
                            let api_tab = api.clone();
                            let is_active = active_tab == id;
                            rsx! {
                                button {
                                    key: "{id}",
                                    class: if is_active { "cleaner-tab is-active" } else { "cleaner-tab" },
                                    r#type: "button",
                                    onclick: move |_| {
                                        tab.set(id.to_string());
                                        if id == "duplicates"
                                            && duplicates().is_none()
                                            && !dup_loading()
                                        {
                                            let p = current_path();
                                            let api = api_tab.clone();
                                            let min_sz = dup_min_size();
                                            let hid = include_hidden();
                                            spawn(async move {
                                                run_duplicates(
                                                    api,
                                                    p,
                                                    min_sz,
                                                    hid,
                                                    duplicates,
                                                    dup_loading,
                                                    toast,
                                                )
                                                .await;
                                            });
                                        }
                                        if id == "leftovers"
                                            && leftovers().is_none()
                                            && !leftovers_loading()
                                        {
                                            let api = api_tab.clone();
                                            spawn(async move {
                                                run_leftovers(
                                                    api,
                                                    leftovers,
                                                    leftovers_loading,
                                                    toast,
                                                )
                                                .await;
                                            });
                                        }
                                    },
                                    "{label}"
                                }
                            }
                        }
                    }
                }

                if active_tab == "folders" {
                    div { class: "cleaner-panel",
                        if sc.top_folders.is_empty() {
                            div { class: "cleaner-empty",
                                Icon { kind: IconKind::Folder, size: 28 }
                                p { "No subfolders in this location." }
                            }
                        } else {
                            div { class: "cleaner-list-head",
                                span { "Folder" }
                                span { "Size" }
                            }
                            for f in sc.top_folders.iter() {
                                {
                                    let path_sel = f.path.clone();
                                    let path_open = f.path.clone();
                                    let name = f.name.clone();
                                    let is_sel = selected.read().contains(&path_sel);
                                    let pct = if sc.total_bytes > 0 {
                                        ((f.size as f64 / sc.total_bytes as f64) * 100.0).min(100.0)
                                    } else {
                                        0.0
                                    };
                                    let pct_style = format!("width: {:.1}%;", pct);
                                    let pct_label = format!("{:.1}%", pct);
                                    let api_open = api.clone();
                                    rsx! {
                                        div {
                                            key: "{path_sel}",
                                            class: if is_sel { "cleaner-row is-selected" } else { "cleaner-row" },
                                            onclick: move |_| toggle_selected(&path_sel, selected),
                                            span {
                                                class: if is_sel { "cleaner-check is-checked" } else { "cleaner-check" },
                                                if is_sel {
                                                    Icon { kind: IconKind::Check, size: 12 }
                                                }
                                            }
                                            div { class: "cleaner-row-main",
                                                div { class: "cleaner-row-title",
                                                    Icon { kind: IconKind::Folder, size: 16 }
                                                    span { class: "cleaner-row-name", "{name}" }
                                                }
                                                div { class: "cleaner-bar-track",
                                                    div { class: "cleaner-bar-fill", style: "{pct_style}" }
                                                }
                                                span { class: "cleaner-row-sub",
                                                    "{f.file_count} files - {f.dir_count} folders - {pct_label}"
                                                }
                                            }
                                            div { class: "cleaner-row-side",
                                                strong { class: "cleaner-row-size", "{fmt_bytes(f.size)}" }
                                                button {
                                                    class: "cleaner-open-btn",
                                                    r#type: "button",
                                                    title: "Scan this folder",
                                                    onclick: move |e| {
                                                        e.stop_propagation();
                                                        let p = path_open.clone();
                                                        current_path.set(p.clone());
                                                        let api = api_open.clone();
                                                        spawn(async move {
                                                            run_scan(
                                                                api,
                                                                p,
                                                                include_hidden(),
                                                                scan,
                                                                scanning,
                                                                selected,
                                                                duplicates,
                                                                toast,
                                                            )
                                                            .await;
                                                        });
                                                    },
                                                    Icon { kind: IconKind::ChevronRight, size: 15 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if !sc.empty_folders.is_empty() {
                            div { class: "cleaner-section-head",
                                span { "Empty folders" }
                                span { "{sc.empty_folders_total}" }
                            }
                            for p in sc.empty_folders.iter() {
                                {
                                    let path_sel = p.clone();
                                    let name = file_name_of(p);
                                    let parent = parent_of(p);
                                    let is_sel = selected.read().contains(&path_sel);
                                    rsx! {
                                        div {
                                            key: "empty-{path_sel}",
                                            class: if is_sel { "cleaner-row is-selected" } else { "cleaner-row" },
                                            onclick: move |_| toggle_selected(&path_sel, selected),
                                            span {
                                                class: if is_sel { "cleaner-check is-checked" } else { "cleaner-check" },
                                                if is_sel {
                                                    Icon { kind: IconKind::Check, size: 12 }
                                                }
                                            }
                                            div { class: "cleaner-row-main",
                                                div { class: "cleaner-row-title",
                                                    Icon { kind: IconKind::Folder, size: 16 }
                                                    span { class: "cleaner-row-name", "{name}" }
                                                }
                                                span { class: "cleaner-row-sub", "{parent}" }
                                            }
                                            div { class: "cleaner-row-side",
                                                strong { class: "cleaner-row-size", "Empty" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if active_tab == "files" {
                    div { class: "cleaner-panel",
                        if sc.top_files.is_empty() {
                            div { class: "cleaner-empty",
                                Icon { kind: IconKind::File, size: 28 }
                                p { "No files found in this location." }
                            }
                        } else {
                            div { class: "cleaner-list-head",
                                span { "Largest files" }
                                span { "Size" }
                            }
                            for f in sc.top_files.iter() {
                                {
                                    let path_sel = f.path.clone();
                                    let name = f.name.clone();
                                    let parent = parent_of(&f.path);
                                    let kind = file_icon(&f.kind, &f.ext);
                                    let ext_label = if f.ext.is_empty() { "file".to_string() } else { f.ext.to_uppercase() };
                                    let is_sel = selected.read().contains(&path_sel);
                                    rsx! {
                                        div {
                                            key: "{path_sel}",
                                            class: if is_sel { "cleaner-row is-selected" } else { "cleaner-row" },
                                            onclick: move |_| toggle_selected(&path_sel, selected),
                                            span {
                                                class: if is_sel { "cleaner-check is-checked" } else { "cleaner-check" },
                                                if is_sel {
                                                    Icon { kind: IconKind::Check, size: 12 }
                                                }
                                            }
                                            div { class: "cleaner-row-main",
                                                div { class: "cleaner-row-title",
                                                    Icon { kind, size: 16 }
                                                    span { class: "cleaner-row-name", "{name}" }
                                                    span { class: "cleaner-badge", "{ext_label}" }
                                                }
                                                span { class: "cleaner-row-sub", "{parent}" }
                                            }
                                            div { class: "cleaner-row-side",
                                                strong { class: "cleaner-row-size", "{fmt_bytes(f.size)}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if active_tab == "duplicates" {
                    div { class: "cleaner-panel",
                        div { class: "cleaner-dup-bar",
                            span { class: "cleaner-dup-hint", "Same-size files checked with a fast SHA-256 fingerprint." }
                            div { class: "cleaner-dup-controls",
                                select {
                                    class: "cleaner-select small",
                                    value: "{min_size_now}",
                                    disabled: dup_loading_now,
                                    aria_label: "Minimum duplicate file size",
                                    onchange: move |evt| {
                                        let v = evt.value().parse::<u64>().unwrap_or(1024 * 1024);
                                        dup_min_size.set(v);
                                        let p = current_path();
                                        let api = api_dup_min.clone();
                                        let hid = include_hidden();
                                        spawn(async move {
                                            run_duplicates(
                                                api,
                                                p,
                                                v,
                                                hid,
                                                duplicates,
                                                dup_loading,
                                                toast,
                                            )
                                            .await;
                                        });
                                    },
                                    option { value: "1", "Any size" }
                                    option { value: "102400", "100 KB+" }
                                    option { value: "1048576", "1 MB+" }
                                    option { value: "10485760", "10 MB+" }
                                    option { value: "104857600", "100 MB+" }
                                }
                                button {
                                    class: "btn-secondary cleaner-dup-btn",
                                    r#type: "button",
                                    disabled: dup_loading_now,
                                    onclick: move |_| {
                                        let p = current_path();
                                        let api = api_dup_btn.clone();
                                        let hid = include_hidden();
                                        let min_sz = dup_min_size();
                                        spawn(async move {
                                            run_duplicates(
                                                api,
                                                p,
                                                min_sz,
                                                hid,
                                                duplicates,
                                                dup_loading,
                                                toast,
                                            )
                                            .await;
                                        });
                                    },
                                    if dup_loading_now { "Scanning." } else { "Find duplicates" }
                                }
                            }
                        }

                        if dup_loading_now {
                            div { class: "cleaner-empty",
                                p { "Scanning for duplicates." }
                            }
                        } else if let Some(ref d) = dup_data {
                            if d.truncated {
                                div { class: "cleaner-notice",
                                    Icon { kind: IconKind::Alert, size: 15 }
                                    span { "Duplicate scan stopped at the file limit - open a smaller folder for complete results." }
                                }
                            }
                            if d.groups.is_empty() {
                                div { class: "cleaner-empty",
                                    Icon { kind: IconKind::Check, size: 28 }
                                    p { "No duplicate files found ({d.scanned_files} files scanned)." }
                                }
                            } else {
                                div { class: "cleaner-dup-summary",
                                    strong { "{d.total_groups} duplicate group(s)" }
                                    span { "Potential savings: {fmt_bytes(d.total_wasted_bytes)} - {d.candidate_files} candidates from {d.scanned_files} files" }
                                }
                                for (gi, g) in d.groups.iter().enumerate() {
                                    {
                                        let extras: Vec<String> = g
                                            .items
                                            .iter()
                                            .skip(1)
                                            .map(|it| it.path.clone())
                                            .collect();
                                        let extras_for_click = extras.clone();
                                        let group_wasted = g.wasted_bytes;
                                        let group_size = g.size;
                                        let group_count = g.count;
                                        rsx! {
                                            div { key: "grp-{gi}", class: "cleaner-dup-group",
                                                div { class: "cleaner-dup-group-head",
                                                    div { class: "cleaner-dup-group-title",
                                                        strong { "{group_count} copies" }
                                                        span { "{fmt_bytes(group_size)} each - {fmt_bytes(group_wasted)} wasted" }
                                                    }
                                                    if extras.len() > 0 {
                                                        button {
                                                            class: "cleaner-link-btn",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                let mut s = selected.write();
                                                                for p in &extras_for_click {
                                                                    s.insert(p.clone());
                                                                }
                                                            },
                                                            "Select extras"
                                                        }
                                                    }
                                                }
                                                for it in g.items.iter() {
                                                    {
                                                        let path_sel = it.path.clone();
                                                        let name = it.name.clone();
                                                        let parent = parent_of(&it.path);
                                                        let is_sel = selected.read().contains(&path_sel);
                                                        rsx! {
                                                            div {
                                                                key: "{path_sel}",
                                                                class: if is_sel { "cleaner-row is-selected compact" } else { "cleaner-row compact" },
                                                                onclick: move |_| toggle_selected(&path_sel, selected),
                                                                span {
                                                                    class: if is_sel { "cleaner-check is-checked" } else { "cleaner-check" },
                                                                    if is_sel {
                                                                        Icon { kind: IconKind::Check, size: 12 }
                                                                    }
                                                                }
                                                                div { class: "cleaner-row-main",
                                                                    span { class: "cleaner-row-name", "{name}" }
                                                                    span { class: "cleaner-row-sub", "{parent}" }
                                                                }
                                                                span { class: "cleaner-row-size", "{fmt_bytes(it.size)}" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "cleaner-empty",
                                Icon { kind: IconKind::Layers, size: 28 }
                                p { "Run Find duplicates to look for identical files in this folder." }
                            }
                        }
                    }
                } else if active_tab == "junk" {
                    div { class: "cleaner-panel",
                        div { class: "cleaner-junk-grid",
                            for (key, label) in [
                                ("apk", "APK bundles"),
                                ("installers", "Installers"),
                                ("archives", "Archives"),
                                ("temp", "Temp & logs"),
                                ("screen_recordings", "Screen recordings"),
                            ] {
                                {
                                    let (cnt, byt) = junk_counts(&sc.junk, key);
                                    rsx! {
                                        div { key: "{key}", class: "cleaner-junk-card",
                                            span { class: "cleaner-stat-label", "{label}" }
                                            strong { class: "cleaner-stat-value", "{fmt_bytes(byt)}" }
                                            span { class: "cleaner-stat-sub", "{cnt} file(s)" }
                                        }
                                    }
                                }
                            }
                        }
                        if sc.junk_files.is_empty() {
                            div { class: "cleaner-empty",
                                Icon { kind: IconKind::Check, size: 28 }
                                p { "No junk candidates found in this location." }
                            }
                        } else {
                            div { class: "cleaner-list-head",
                                span { "Largest junk candidates" }
                                span { "Size" }
                            }
                            for f in sc.junk_files.iter() {
                                {
                                    let path_sel = f.path.clone();
                                    let name = f.name.clone();
                                    let parent = parent_of(&f.path);
                                    let cat_label = junk_label(&f.category);
                                    let kind = file_icon("", &f.ext);
                                    let is_sel = selected.read().contains(&path_sel);
                                    rsx! {
                                        div {
                                            key: "{path_sel}",
                                            class: if is_sel { "cleaner-row is-selected" } else { "cleaner-row" },
                                            onclick: move |_| toggle_selected(&path_sel, selected),
                                            span {
                                                class: if is_sel { "cleaner-check is-checked" } else { "cleaner-check" },
                                                if is_sel {
                                                    Icon { kind: IconKind::Check, size: 12 }
                                                }
                                            }
                                            div { class: "cleaner-row-main",
                                                div { class: "cleaner-row-title",
                                                    Icon { kind, size: 16 }
                                                    span { class: "cleaner-row-name", "{name}" }
                                                    span { class: "cleaner-badge", "{cat_label}" }
                                                }
                                                span { class: "cleaner-row-sub", "{parent}" }
                                            }
                                            div { class: "cleaner-row-side",
                                                strong { class: "cleaner-row-size", "{fmt_bytes(f.size)}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if active_tab == "leftovers" {
                    div { class: "cleaner-panel",
                        if leftovers_loading_now && leftovers_data.is_none() {
                            div { class: "cleaner-empty",
                                p { "Scanning AppData leftovers and the Uninstall registry." }
                            }
                        } else if let Some(ref lr) = leftovers_data {
                            if !lr.supported {
                                div { class: "cleaner-empty",
                                    Icon { kind: IconKind::Alert, size: 28 }
                                    p { if lr.message.is_empty() { "Leftover cleanup is only available on the Windows desktop app." } else { "{lr.message}" } }
                                }
                            } else {
                                div { class: "cleaner-summary-grid",
                                    div { class: "cleaner-stat-card",
                                        span { class: "cleaner-stat-label", "Leftover candidates" }
                                        strong { class: "cleaner-stat-value", "{fmt_bytes(lr.total_bytes)}" }
                                        span { class: "cleaner-stat-sub", "{lr.entries_total} item(s) - review first" }
                                    }
                                    div { class: "cleaner-stat-card",
                                        span { class: "cleaner-stat-label", "Installed apps" }
                                        strong { class: "cleaner-stat-value", "{lr.installed_apps}" }
                                        span { class: "cleaner-stat-sub", "Uninstall registry entries" }
                                    }
                                    div { class: "cleaner-stat-card",
                                        span { class: "cleaner-stat-label", "Orphan registry entries" }
                                        strong { class: "cleaner-stat-value", "{lr.orphan_entries_total}" }
                                        span { class: "cleaner-stat-sub", "read-only, never removed" }
                                    }
                                    div { class: "cleaner-stat-card",
                                        span { class: "cleaner-stat-label", "Scan time" }
                                        strong { class: "cleaner-stat-value", "{lr.scan_ms} ms" }
                                        span { class: "cleaner-stat-sub", "nothing selected automatically" }
                                    }
                                }
                                div { class: "cleaner-notice",
                                    Icon { kind: IconKind::Alert, size: 15 }
                                    span { "Review before deleting. Only direct children of AppData / ProgramData roots can move to FastMojo Trash. Registry entries are shown read-only and are never modified." }
                                }
                                if lr.truncated {
                                    div { class: "cleaner-notice",
                                        Icon { kind: IconKind::Alert, size: 15 }
                                        span { "Scan stopped at the safety limit. Some entries may not be listed." }
                                    }
                                }
                                if lr.entries.is_empty() {
                                    div { class: "cleaner-empty",
                                        Icon { kind: IconKind::Check, size: 28 }
                                        p { "No leftover app-data candidates found." }
                                    }
                                } else {
                                    div { class: "cleaner-list-head",
                                        span { "App data leftovers" }
                                        span { "Size" }
                                    }
                                    for e_item in lr.entries.iter() {
                                        {
                                            let path_sel = e_item.path.clone();
                                            let name = e_item.name.clone();
                                            let parent = parent_of(&e_item.path);
                                            let reason = e_item.reason.clone();
                                            let is_sel = leftover_selected.read().contains(&path_sel);
                                            let conf_badge = if e_item.confidence == "likely" {
                                                "Likely leftover"
                                            } else {
                                                "Review"
                                            };
                                            let kind = if e_item.kind == "dir" {
                                                IconKind::Folder
                                            } else {
                                                IconKind::File
                                            };
                                            rsx! {
                                                div {
                                                    key: "{path_sel}",
                                                    class: if is_sel { "cleaner-row is-selected" } else { "cleaner-row" },
                                                    onclick: move |_| toggle_selected(&path_sel, leftover_selected),
                                                    span {
                                                        class: if is_sel { "cleaner-check is-checked" } else { "cleaner-check" },
                                                        if is_sel {
                                                            Icon { kind: IconKind::Check, size: 12 }
                                                        }
                                                    }
                                                    div { class: "cleaner-row-main",
                                                        div { class: "cleaner-row-title",
                                                            Icon { kind, size: 16 }
                                                            span { class: "cleaner-row-name", "{name}" }
                                                            span { class: "cleaner-badge", "{conf_badge}" }
                                                        }
                                                        span { class: "cleaner-row-sub", "{reason} - {parent}" }
                                                    }
                                                    div { class: "cleaner-row-side",
                                                        strong { class: "cleaner-row-size", "{fmt_bytes(e_item.size)}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if !lr.orphan_entries.is_empty() {
                                    div { class: "cleaner-section-head",
                                        span { "Orphan uninstall registry entries" }
                                        span { "Read-only" }
                                    }
                                    for o in lr.orphan_entries.iter() {
                                        {
                                            let title = if o.publisher.is_empty() {
                                                o.name.clone()
                                            } else {
                                                format!("{} - {}", o.name, o.publisher)
                                            };
                                            let sub = if o.install_location.is_empty() {
                                                o.reason.clone()
                                            } else {
                                                format!("{} - {}", o.reason, o.install_location)
                                            };
                                            rsx! {
                                                div { key: "{o.registry_path}", class: "cleaner-row is-readonly",
                                                    div { class: "cleaner-row-main",
                                                        div { class: "cleaner-row-title",
                                                            Icon { kind: IconKind::Alert, size: 16 }
                                                            span { class: "cleaner-row-name", "{title}" }
                                                            span { class: "cleaner-badge", "Registry - read-only" }
                                                        }
                                                        span { class: "cleaner-row-sub", "{sub}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if !lr.scanned_roots.is_empty() {
                                    div { class: "cleaner-empty",
                                        p { "Scanned roots: {lr.scanned_roots.join(\", \")}" }
                                    }
                                }
                            }
                        } else {
                            div { class: "cleaner-empty",
                                Icon { kind: IconKind::Alert, size: 28 }
                                p { "Run Rescan to check Windows AppData leftovers." }
                            }
                        }
                    }
                }
            } else if !scanning_now {
                div { class: "empty-panel", style: "margin: 24px 0;",
                    Icon { kind: IconKind::Sliders, size: 36 }
                    p { "Choose a folder to analyze its space usage." }
                }
            }

            if sel_count > 0 {
                div { class: "cleaner-float-bar",
                    span { class: "cleaner-float-count",
                        if sel_count == 1 {
                            "1 item selected"
                        } else {
                            "{sel_count} items selected"
                        }
                    }
                    div { class: "cleaner-float-actions",
                        button {
                            class: "btn-secondary",
                            r#type: "button",
                            disabled: deleting_now,
                            onclick: move |_| {
                                if on_leftovers_tab {
                                    leftover_selected.write().clear();
                                } else {
                                    selected.write().clear();
                                }
                            },
                            "Clear"
                        }
                        button {
                            class: "btn-primary cleaner-trash-btn",
                            r#type: "button",
                            disabled: deleting_now,
                            onclick: move |_| confirm_trash.set(true),
                            Icon { kind: IconKind::Trash, size: 15 }
                            span { "Move to Trash" }
                        }
                    }
                }
            }

            if confirm_trash() {
                div {
                    class: "fma-del-backdrop",
                    role: "dialog",
                    aria_modal: "true",
                    onclick: move |_| {
                        if !deleting() {
                            confirm_trash.set(false);
                        }
                    },
                    div {
                        class: "fma-del-sheet",
                        onclick: move |e| e.stop_propagation(),
                        h3 { class: "fma-del-title", "Move to Trash?" }
                        p { class: "fma-del-body",
                            "Move {sel_count} selected item(s) to FastMojo Trash? You can restore files from Trash later. Registry entries are never modified."
                        }
                        div { class: "fma-del-actions",
                            button {
                                class: "fma-del-btn is-cancel",
                                r#type: "button",
                                disabled: deleting_now,
                                onclick: move |_| confirm_trash.set(false),
                                "Cancel"
                            }
                            button {
                                class: "fma-del-btn is-delete",
                                r#type: "button",
                                disabled: deleting_now,
                                onclick: move |_| {
                                    let paths: Vec<String> = if on_leftovers_tab {
                                        leftover_selected.read().iter().cloned().collect()
                                    } else {
                                        selected.read().iter().cloned().collect()
                                    };
                                    let hidden = include_hidden();
                                    let min_sz = dup_min_size();
                                    let p = current_path();
                                    if on_leftovers_tab {
                                        let api = api_leftover_trash.clone();
                                        spawn(async move {
                                            delete_leftovers_async(
                                                api,
                                                paths,
                                                leftover_selected,
                                                confirm_trash,
                                                deleting,
                                                leftovers,
                                                leftovers_loading,
                                                toast,
                                            )
                                            .await;
                                        });
                                    } else {
                                        let api = api_trash.clone();
                                        spawn(async move {
                                            delete_paths_async(
                                                api,
                                                paths,
                                                hidden,
                                                min_sz,
                                                p,
                                                selected,
                                                confirm_trash,
                                                deleting,
                                                scan,
                                                scanning,
                                                duplicates,
                                                dup_loading,
                                                toast,
                                            )
                                            .await;
                                        });
                                    }
                                },
                                if deleting_now { "Moving." } else { "Move to Trash" }
                            }
                        }
                    }
                }
            }
        }
    }
}
