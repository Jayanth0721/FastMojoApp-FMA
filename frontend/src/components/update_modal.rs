use dioxus::prelude::*;

use crate::api::types::UpdateDownloadStatus;
use crate::api::use_api_client;
use crate::app::UpdateState;
use crate::components::icons::{Icon, IconKind};
use crate::components::logo::Logo;
use crate::components::toast::use_toast;

pub const UPDATE_LAST_CHECK_KEY: &str = "fma_update_last_check_ms";
pub const UPDATE_SKIPPED_VERSION_KEY: &str = "fma_update_skipped_version";
pub const UPDATE_CHECK_INTERVAL_MS: f64 = 7.0 * 24.0 * 60.0 * 60.0 * 1000.0;

pub fn now_epoch_ms() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0.0
    }
}

fn format_user_release_notes(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("### platform-wise downloads")
            || lower.starts_with("### downloads")
            || lower.starts_with("<details>")
            || lower.starts_with("**full changelog**")
            || trimmed == "---"
        {
            break;
        }
        if trimmed.is_empty() {
            if !lines.is_empty() && !lines.last().is_some_and(|l| l.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        let stripped = trimmed
            .trim_start_matches('#')
            .trim()
            .replace("**", "")
            .replace('`', "");
        if stripped.is_empty() {
            continue;
        }
        if let Some(rest) = stripped.strip_prefix("- ") {
            lines.push(format!("• {rest}"));
        } else {
            lines.push(stripped);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        "Bug fixes and improvements.".to_string()
    } else {
        lines.join("\n")
    }
}

pub fn read_local_pref(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(key).ok().flatten())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        None
    }
}

pub fn write_local_pref(key: &str, value: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.set_item(key, value);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (key, value);
    }
}

pub fn should_auto_check_update(now_ms: f64) -> bool {
    let Some(raw) = read_local_pref(UPDATE_LAST_CHECK_KEY) else {
        return true;
    };
    let Ok(last) = raw.parse::<f64>() else {
        return true;
    };
    now_ms - last >= UPDATE_CHECK_INTERVAL_MS || now_ms < last
}

pub fn stamp_last_check(now_ms: f64) {
    if now_ms > 0.0 {
        write_local_pref(UPDATE_LAST_CHECK_KEY, &format!("{now_ms:.0}"));
    }
}

fn fmt_mb(bytes: u64) -> String {
    format!("{:.1} MB", (bytes as f64) / (1024.0 * 1024.0))
}

#[component]
pub fn UpdateModal() -> Element {
    let mut update_state = use_context::<UpdateState>();
    let api = use_api_client();
    let mut toast = use_toast();
    let mut dl_state = use_signal(UpdateDownloadStatus::default);
    let mut launching = use_signal(|| false);

    if !*update_state.open.read() {
        return rsx! {};
    }
    let Some(info) = update_state.available.read().clone() else {
        return rsx! {};
    };
    let safe_download_url = if info.download_url.starts_with("https://") {
        info.download_url.clone()
    } else if info.release_url.starts_with("https://") {
        info.release_url.clone()
    } else {
        "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest".to_string()
    };
    let fallback_url = safe_download_url.clone();
    let platform_label = match info.platform.as_str() {
        "android" => "Android APK (arm64-v8a)",
        "windows" => "Windows Desktop",
        _ => "Release Download",
    };
    let skipped_ver = info.latest_version.clone();
    let asset_name_for_dl = info.asset_name.clone();
    let cur_dl = dl_state.read().clone();
    let is_downloading = cur_dl.status == "downloading";
    let is_done = cur_dl.status == "done";
    let is_error = cur_dl.status == "error";
    let progress_pct = cur_dl.percent.clamp(0.0, 100.0);

    rsx! {
        div {
            class: "modal-backdrop",
            role: "dialog",
            aria_modal: "true",
            aria_labelledby: "update-modal-heading",
            onclick: move |_| {
                if !is_downloading {
                    update_state.open.set(false);
                }
            },
            div {
                class: "modal-dialog",
                style: "max-width: 480px;",
                onclick: move |e| e.stop_propagation(),
                div { class: "modal-header",
                    div { style: "display: flex; align-items: center; gap: 14px;",
                        div { class: "update-modal-logo",
                            Logo { compact: true }
                        }
                        div {
                            h3 { id: "update-modal-heading", style: "margin: 0;", "Update Available" }
                            span { style: "margin-top: 2px; display: inline-block; font-size: 0.82rem; font-weight: 500; color: var(--text-secondary);",
                                "v{info.current_version} → v{info.latest_version}"
                            }
                        }
                    }
                    button {
                        class: "icon-button sm",
                        r#type: "button",
                        title: "Close",
                        aria_label: "Close update dialog",
                        disabled: is_downloading,
                        onclick: move |_| update_state.open.set(false),
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }
                div { class: "modal-body",
                    p { class: "setup-lead", style: "margin-top: 0;",
                        "A new version is ready for {platform_label}."
                    }
                    if !info.asset_name.is_empty() {
                        div { class: "storage-row", style: "margin-bottom: 10px;",
                            span { "Package" }
                            code { "{info.asset_name}" }
                        }
                    }
                    if is_downloading {
                        div { class: "fma-update-progress-wrap",
                            div { class: "fma-update-progress-track",
                                div {
                                    class: "fma-update-progress-fill",
                                    style: format!("width: {:.1}%;", progress_pct.max(4.0)),
                                }
                            }
                            div { class: "fma-update-progress-meta",
                                span {
                                    span { class: "fma-update-dot" }
                                    "Downloading update…"
                                }
                                span {
                                    if cur_dl.total_bytes > 0 {
                                        "{fmt_mb(cur_dl.downloaded_bytes)} / {fmt_mb(cur_dl.total_bytes)} ({progress_pct:.0}%)"
                                    } else {
                                        "{fmt_mb(cur_dl.downloaded_bytes)}"
                                    }
                                }
                            }
                        }
                    } else if is_done {
                        div { class: "fma-update-progress-wrap",
                            div { class: "fma-update-progress-track",
                                div {
                                    class: "fma-update-progress-fill",
                                    style: "width: 100%; animation: none; background: var(--primary);",
                                }
                            }
                            div { class: "fma-update-progress-meta",
                                span { style: "color: var(--text-primary); font-weight: 600;",
                                    "Download complete — ready to install"
                                }
                                span { "{fmt_mb(cur_dl.downloaded_bytes)}" }
                            }
                            if !cur_dl.file_path.is_empty() {
                                code { style: "font-size: 0.74rem; opacity: 0.8; word-break: break-all;", "{cur_dl.file_path}" }
                            }
                        }
                    } else if is_error {
                        div { class: "transfer-alert error", style: "margin-top: 10px;",
                            span { "In-app download failed: {cur_dl.error}" }
                        }
                    }
                    if !is_downloading {
                        {
                            let clean_notes = format_user_release_notes(&info.release_notes);
                            if !clean_notes.is_empty() {
                                rsx! {
                                    div {
                                        style: "margin-top: 10px; padding: 10px 12px; border-radius: var(--radius-md); border: 1px solid var(--border-subtle); background: rgba(255,255,255,0.03); max-height: 160px; overflow-y: auto; white-space: pre-wrap; font-size: 0.84rem; color: var(--text-secondary); line-height: 1.5;",
                                        "{clean_notes}"
                                    }
                                }
                            } else {
                                rsx! {}
                            }
                        }
                    }
                }
                div { class: "modal-footer", style: "display: flex; justify-content: space-between; align-items: center; gap: 8px; flex-wrap: wrap;",
                    button {
                        class: "btn-ghost sm",
                        disabled: is_downloading,
                        onclick: move |_| {
                            write_local_pref(UPDATE_SKIPPED_VERSION_KEY, &skipped_ver);
                            stamp_last_check(now_epoch_ms());
                            update_state.open.set(false);
                        },
                        "Skip this version"
                    }
                    div { style: "display: flex; gap: 8px; flex-wrap: wrap;",
                        if is_error {
                            a {
                                class: "button secondary sm",
                                href: "{fallback_url}",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "Open on GitHub"
                            }
                        } else if !is_done && !is_downloading {
                            button {
                                class: "button secondary sm",
                                onclick: move |_| {
                                    stamp_last_check(now_epoch_ms());
                                    update_state.open.set(false);
                                },
                                "Remind me in 7 days"
                            }
                        }
                        if is_done {
                            button {
                                class: "button primary sm",
                                disabled: launching(),
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        let api = api.clone();
                                        launching.set(true);
                                        spawn(async move {
                                            match api.install_downloaded_update().await {
                                                Ok(res) if res.success => {
                                                    toast.success(res.message);
                                                    stamp_last_check(now_epoch_ms());
                                                    update_state.open.set(false);
                                                }
                                                Ok(res) => {
                                                    let fp = res.file_path.clone();
                                                    if fp.to_ascii_lowercase().ends_with(".apk") {
                                                        let fp_j = serde_json::to_string(&fp).unwrap_or_else(|_| "\"\"".to_string());
                                                        let _ = document::eval(&format!(
                                                            "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'install_apk', path: {fp_j} }})); dioxus.send(true); }} else {{ dioxus.send(false); }}"
                                                        ));
                                                        toast.info("Launching Android APK installer…");
                                                        stamp_last_check(now_epoch_ms());
                                                        update_state.open.set(false);
                                                    } else {
                                                        toast.info(res.message);
                                                    }
                                                }
                                                Err(e) => toast.error(e),
                                            }
                                            launching.set(false);
                                        });
                                    }
                                },
                                if launching() { "Launching…" } else { "Install Update" }
                            }
                        } else {
                            button {
                                class: "button primary sm",
                                disabled: is_downloading,
                                onclick: {
                                    let api = api.clone();
                                    let dl_url = safe_download_url.clone();
                                    let dl_asset = asset_name_for_dl.clone();
                                    move |_| {
                                        let api = api.clone();
                                        let dl_url = dl_url.clone();
                                        let dl_asset = dl_asset.clone();
                                        stamp_last_check(now_epoch_ms());
                                        dl_state.set(UpdateDownloadStatus {
                                            status: "downloading".to_string(),
                                            asset_name: dl_asset.clone(),
                                            ..Default::default()
                                        });
                                        spawn(async move {
                                            match api.start_update_download(&dl_url, &dl_asset).await {
                                                Ok(st) => dl_state.set(st),
                                                Err(e) => {
                                                    dl_state.set(UpdateDownloadStatus {
                                                        status: "error".to_string(),
                                                        error: e,
                                                        ..Default::default()
                                                    });
                                                    return;
                                                }
                                            }
                                            loop {
                                                let _ = document::eval("new Promise(r => setTimeout(r, 350))").await;
                                                match api.get_update_download_status().await {
                                                    Ok(st) => {
                                                        let done_or_err = st.status == "done" || st.status == "error" || st.status == "idle";
                                                        dl_state.set(st);
                                                        if done_or_err {
                                                            break;
                                                        }
                                                    }
                                                    Err(e) => {
                                                        dl_state.set(UpdateDownloadStatus {
                                                            status: "error".to_string(),
                                                            error: e,
                                                            ..Default::default()
                                                        });
                                                        break;
                                                    }
                                                }
                                            }
                                        });
                                    }
                                },
                                if is_downloading { "Downloading…" } else { "Download Update" }
                            }
                        }
                    }
                }
            }
        }
    }
}
