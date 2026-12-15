use dioxus::prelude::*;

use crate::app::UpdateState;
use crate::components::icons::{Icon, IconKind};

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

#[component]
pub fn UpdateModal() -> Element {
    let mut update_state = use_context::<UpdateState>();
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
    let platform_label = match info.platform.as_str() {
        "android" => "Android APK (arm64-v8a)",
        "windows" => "Windows Desktop",
        _ => "Release Download",
    };
    let skipped_ver = info.latest_version.clone();

    rsx! {
        div {
            class: "modal-backdrop",
            role: "dialog",
            aria_modal: "true",
            aria_labelledby: "update-modal-heading",
            onclick: move |_| update_state.open.set(false),
            div {
                class: "modal-dialog",
                style: "max-width: 480px;",
                onclick: move |e| e.stop_propagation(),
                div { class: "modal-header",
                    div { style: "display: flex; align-items: center; gap: 10px;",
                        Icon { kind: IconKind::Refresh, size: 18 }
                        div {
                            h3 { id: "update-modal-heading", style: "margin: 0;", "Update Available" }
                            span { class: "badge badge-success", style: "margin-top: 4px; display: inline-block;",
                                "v{info.current_version} → v{info.latest_version}"
                            }
                        }
                    }
                    button {
                        class: "icon-button sm",
                        r#type: "button",
                        title: "Close",
                        aria_label: "Close update dialog",
                        onclick: move |_| update_state.open.set(false),
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }
                div { class: "modal-body",
                    p { class: "setup-lead", style: "margin-top: 0;",
                        "A newer FastMojoApp release is ready for {platform_label}."
                    }
                    if !info.asset_name.is_empty() {
                        div { class: "storage-row", style: "margin-bottom: 10px;",
                            span { "Package" }
                            code { "{info.asset_name}" }
                        }
                    }
                    if !info.release_notes.is_empty() {
                        div {
                            style: "padding: 10px 12px; border-radius: var(--radius-md); border: 1px solid var(--border-subtle); background: rgba(255,255,255,0.03); max-height: 180px; overflow-y: auto; white-space: pre-wrap; font-size: 0.84rem; color: var(--text-secondary); line-height: 1.45;",
                            "{info.release_notes}"
                        }
                    }
                }
                div { class: "modal-footer", style: "display: flex; justify-content: space-between; align-items: center; gap: 8px; flex-wrap: wrap;",
                    button {
                        class: "btn-ghost sm",
                        onclick: move |_| {
                            write_local_pref(UPDATE_SKIPPED_VERSION_KEY, &skipped_ver);
                            stamp_last_check(now_epoch_ms());
                            update_state.open.set(false);
                        },
                        "Skip this version"
                    }
                    div { style: "display: flex; gap: 8px; flex-wrap: wrap;",
                        button {
                            class: "button secondary sm",
                            onclick: move |_| {
                                stamp_last_check(now_epoch_ms());
                                update_state.open.set(false);
                            },
                            "Remind me in 7 days"
                        }
                        a {
                            class: "button primary sm",
                            href: "{safe_download_url}",
                            target: "_blank",
                            rel: "noopener noreferrer",
                            onclick: move |_| {
                                stamp_last_check(now_epoch_ms());
                                update_state.open.set(false);
                            },
                            "Download Update"
                        }
                    }
                }
            }
        }
    }
}
