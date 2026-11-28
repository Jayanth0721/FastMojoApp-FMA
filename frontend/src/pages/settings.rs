use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::{BackendHealthState, ThemeState};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[component]
pub fn Settings() -> Element {
    let mut theme = use_context::<ThemeState>();
    let mut health_state = use_context::<BackendHealthState>();
    let api = use_api_client();
    let mut toast = use_toast();
    let mut checking = use_signal(|| false);
    let mut cloud_configs = use_signal(|| None::<Vec<crate::api::types::CloudConfig>>);
    let mut testing_provider = use_signal(|| None::<String>);
    let mut test_result = use_signal(|| None::<(String, bool, String)>);
    let dark = *theme.dark.read();

    use_effect({
        let api = api.clone();
        move || {
            let api = api.clone();
            spawn(async move {
                if let Ok(res) = api.get_cloud_configs().await {
                    cloud_configs.set(Some(res.configs));
                }
            });
        }
    });

    let health_snapshot = health_state.health.read().clone();

    rsx! {
        section { class: "workspace-page",
            div { class: "workspace-hero settings-hero",
                div { class: "workspace-icon",
                    Icon { kind: IconKind::Settings, size: 30 }
                }
                div { class: "workspace-hero-text",
                    h1 { "Workspace Settings" }
                    p { "Configure appearance, inspect backend capabilities, storage directories, and Cloud/NAS links." }
                }
            }

            div { class: "settings-grid",
                section { class: "settings-card",
                    div { class: "setting-row",
                        div {
                            h2 { "Appearance" }
                            p { "Choose between the clean light theme and high-contrast dark theme." }
                        }
                        div { class: "segmented-control",
                            button {
                                class: if !dark { "selected" } else { "" },
                                onclick: move |_| theme.dark.set(false),
                                Icon { kind: IconKind::Sun, size: 15 }
                                span { "Light" }
                            }
                            button {
                                class: if dark { "selected" } else { "" },
                                onclick: move |_| theme.dark.set(true),
                                Icon { kind: IconKind::Moon, size: 15 }
                                span { "Dark" }
                            }
                        }
                    }
                }

                section { class: "settings-card",
                    div { class: "setting-header-row",
                        div {
                            h2 { "Backend Diagnostics" }
                            p { "Connection status and installed conversion / media inspection tools." }
                        }
                        button {
                            class: "button secondary sm",
                            disabled: checking(),
                            onclick: move |_| {
                                let api = api.clone();
                                checking.set(true);
                                spawn(async move {
                                    let res = api.health().await;
                                    let ok = res.is_ok();
                                    health_state.health.set(Some(res));
                                    checking.set(false);
                                    if ok {
                                        toast.success("Backend connection verified");
                                    } else {
                                        toast.error("Backend unreachable");
                                    }
                                });
                            },
                            Icon { kind: IconKind::Refresh, size: 15 }
                            span { if checking() { "Checking…" } else { "Re-check" } }
                        }
                    }

                    match health_snapshot {
                        None => rsx! {
                            p { class: "status-text", "Checking backend health…" }
                        },
                        Some(Err(err)) => rsx! {
                            div { class: "alert-banner error",
                                Icon { kind: IconKind::Alert, size: 18 }
                                div {
                                    strong { "Backend unreachable" }
                                    p { "{err} — Endpoint: {api.base_url()}" }
                                }
                            }
                        },
                        Some(Ok(info)) => rsx! {
                            div { class: "diagnostics-grid",
                                div { class: "diag-item",
                                    span { class: "diag-label", "API Status" }
                                    span { class: "badge badge-success", "Online · v{info.version}" }
                                }
                                div { class: "diag-item",
                                    span { class: "diag-label", "Endpoint" }
                                    code { class: "diag-code", "{api.base_url()}" }
                                }
                                div { class: "diag-item",
                                    span { class: "diag-label", "PDF → DOCX (PyPDF2 / python-docx)" }
                                    CapabilityBadge { enabled: info.capabilities.pdf_to_docx }
                                }
                                div { class: "diag-item",
                                    span { class: "diag-label", "DOCX → PDF (LibreOffice / Word)" }
                                    CapabilityBadge { enabled: info.capabilities.docx_to_pdf }
                                }
                                div { class: "diag-item",
                                    span { class: "diag-label", "Media Duration (FFprobe)" }
                                    CapabilityBadge { enabled: info.capabilities.ffprobe }
                                }
                                div { class: "diag-item",
                                    span { class: "diag-label", "Image Dimensions (Pillow)" }
                                    CapabilityBadge { enabled: info.capabilities.pillow }
                                }
                            }

                            div { class: "storage-paths",
                                h3 { "Storage Directories" }
                                div { class: "storage-row",
                                    span { "Uploads" }
                                    code { "{info.storage.uploads}" }
                                }
                                div { class: "storage-row",
                                    span { "Converted" }
                                    code { "{info.storage.converted}" }
                                }
                                div { class: "storage-row",
                                    span { "Vault" }
                                    code { "{info.storage.vault}" }
                                }
                            }
                        },
                    }
                }

                // Cloud Drive & Home Server / NAS Section
                section { class: "settings-card",
                    div { class: "setting-header-row",
                        div {
                            h2 {
                                Icon { kind: IconKind::Server, size: 20 }
                                span { style: "margin-left: 8px;", "Cloud & Home Server Integrations" }
                            }
                            p { "Connect your personal CasaOS, TrueNAS, or home media server via WebDAV, or sync with Google Drive & Dropbox." }
                        }
                    }

                    if let Some(list) = cloud_configs.read().as_ref() {
                        div { class: "cloud-providers-list",
                            for cfg in list {
                                {
                                    let prov = cfg.provider.clone();
                                    let prov_test = cfg.provider.clone();
                                    let is_testing = testing_provider() == Some(prov.clone());
                                    let active_res = test_result.read().clone();
                                    let is_webdav = cfg.config_type == "webdav";

                                    rsx! {
                                        div {
                                            key: "{cfg.provider}",
                                            class: "cloud-provider-card",
                                            div { class: "cloud-provider-header",
                                                div { class: "cloud-provider-title",
                                                    if is_webdav {
                                                        Icon { kind: IconKind::Server, size: 20 }
                                                    } else {
                                                        Icon { kind: IconKind::Cloud, size: 20 }
                                                    }
                                                    span { "{cfg.name}" }
                                                    if cfg.enabled {
                                                        span { class: "badge badge-success", "Connected" }
                                                    } else {
                                                        span { class: "badge", style: "opacity: 0.6;", "Optional" }
                                                    }
                                                }
                                                button {
                                                    class: "button secondary sm",
                                                    disabled: is_testing,
                                                    onclick: {
                                                        let api = api.clone();
                                                        let p = prov_test.clone();
                                                        move |_| {
                                                            let api = api.clone();
                                                            let p = p.clone();
                                                            testing_provider.set(Some(p.clone()));
                                                            spawn(async move {
                                                                match api.test_cloud(&p).await {
                                                                    Ok(res) => {
                                                                        let msg = res.message.clone();
                                                                        test_result.set(Some((p.clone(), res.ok, msg.clone())));
                                                                        if res.ok {
                                                                            toast.success(format!("Connected to {} successfully", p));
                                                                        } else {
                                                                            toast.error(msg);
                                                                        }
                                                                    }
                                                                    Err(e) => {
                                                                        test_result.set(Some((p.clone(), false, e.clone())));
                                                                        toast.error(e);
                                                                    }
                                                                }
                                                                testing_provider.set(None);
                                                            });
                                                        }
                                                    },
                                                    Icon { kind: IconKind::Refresh, size: 14 }
                                                    span { if is_testing { "Testing…" } else { "Test Ping" } }
                                                }
                                            }

                                            div { class: "cloud-provider-fields",
                                                div { class: "diag-item",
                                                    span { class: "diag-label", if is_webdav { "Server Address (URL)" } else { "Target Service" } }
                                                    code { class: "diag-code", "{cfg.url}" }
                                                }
                                                div { class: "diag-item",
                                                    span { class: "diag-label", "Target Folder / Path" }
                                                    code { class: "diag-code", "{cfg.path}" }
                                                }
                                                div { class: "diag-item",
                                                    span { class: "diag-label", "Authentication" }
                                                    span { style: "font-size: 0.85rem; color: var(--text-muted);",
                                                        if is_webdav {
                                                            "User: {cfg.username} • WebDAV Digest/Basic"
                                                        } else {
                                                            "OAuth2 / Token Guarded"
                                                        }
                                                    }
                                                }
                                            }

                                            if let Some((target_prov, ok, msg)) = active_res.as_ref() {
                                                if target_prov == &prov {
                                                    div {
                                                        class: if *ok { "alert-banner success" } else { "alert-banner error" },
                                                        style: "margin-top: 8px; font-size: 0.85rem;",
                                                        Icon { kind: if *ok { IconKind::Check } else { IconKind::Alert }, size: 16 }
                                                        span { "{msg}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        p { class: "status-text", "Loading cloud integrations…" }
                    }
                }

                // About FastMojoApp Section
                section { class: "settings-card",
                    div { class: "setting-header-row",
                        div {
                            h2 { "About FastMojoApp" }
                            p { "Local-First Desktop & Web Productivity Suite • Zero Cloud Telemetry" }
                        }
                        span { class: "badge badge-success", "v3.2.0 • Filee & IMAX Edition" }
                    }

                    div { class: "about-grid", style: "display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 14px; margin-top: 14px;",
                        div { class: "diag-item",
                            span { class: "diag-label", "User Interface" }
                            span { style: "font-size: 0.88rem; font-weight: 600; color: var(--text-primary);", "Dioxus 0.6 (Rust / WASM)" }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Backend Engine" }
                            span { style: "font-size: 0.88rem; font-weight: 600; color: var(--text-primary);", "FastAPI (Async Python 3.12)" }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Media Playback" }
                            span { style: "font-size: 0.88rem; font-weight: 600; color: var(--text-primary);", "0-Transcode Bit-for-Bit GPU Direct" }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Converter Core" }
                            span { style: "font-size: 0.88rem; font-weight: 600; color: var(--text-primary);", "Filee Batch Engine + FFmpeg 8.0" }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Aspect Ratios" }
                            span { style: "font-size: 0.88rem; font-weight: 600; color: var(--text-primary);", "1.43:1 IMAX, 16:9, 21:9, 4:3" }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Privacy Pledge" }
                            span { style: "font-size: 0.88rem; font-weight: 600; color: var(--accent-emerald);", "100% Local & Offline • 0 Cloud Leak" }
                        }
                    }

                    div { style: "margin-top: 16px; padding: 14px; background: rgba(255, 255, 255, 0.03); border: 1px solid var(--border-subtle); border-radius: var(--radius-md); font-size: 0.84rem; color: var(--text-secondary); line-height: 1.5;",
                        p { style: "margin: 0 0 6px 0;",
                            strong { style: "color: var(--text-primary);", "Inspiration & Credits: " }
                            "Conversion presets and batch queue design inspired by "
                            strong { "KnifeLemon/Filee" }
                            " (filee.sh). Media decoding powered by FFmpeg and browser hardware acceleration (NVDEC/QuickSync/VCN). Icons rendered via Solar Outline icon system."
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CapabilityBadge(enabled: bool) -> Element {
    if enabled {
        rsx! {
            span { class: "badge badge-success",
                Icon { kind: IconKind::Check, size: 12 }
                span { "Available" }
            }
        }
    } else {
        rsx! {
            span { class: "badge badge-warning",
                Icon { kind: IconKind::Alert, size: 12 }
                span { "Unavailable" }
            }
        }
    }
}
