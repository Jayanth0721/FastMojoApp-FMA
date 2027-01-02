use dioxus::prelude::*;

use crate::api::types::StorageUpdateRequest;
use crate::api::use_api_client;
use crate::app::{BackendHealthState, SetupWizardState, ThemeState, UpdateState};
use crate::components::gesture_prefs::{
    load_gesture_prefs, save_gesture_prefs, GesturePrefs,
};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::components::update_modal::{now_epoch_ms, stamp_last_check};
use crate::path_display::{friendly_storage_path, raw_storage_input};

#[component]
pub fn Settings() -> Element {
    let mut theme = use_context::<ThemeState>();
    let mut health_state = use_context::<BackendHealthState>();
    let mut wizard = use_context::<SetupWizardState>();
    let mut update_state = use_context::<UpdateState>();
    let api = use_api_client();
    let api_update_btn = api.clone();
    let mut toast = use_toast();
    let mut checking = use_signal(|| false);
    let mut checking_update = use_signal(|| false);
    let mut editing_storage = use_signal(|| false);
    let mut storage_root = use_signal(String::new);
    let mut storage_uploads = use_signal(String::new);
    let mut storage_converted = use_signal(String::new);
    let mut storage_vault = use_signal(String::new);
    let mut saving_storage = use_signal(|| false);
    let mut picking_folder = use_signal(|| false);
    let mut cloud_configs = use_signal(|| None::<Vec<crate::api::types::CloudConfig>>);
    let mut testing_provider = use_signal(|| None::<String>);
    let mut test_result = use_signal(|| None::<(String, bool, String)>);
    let mut vault_autosave = use_signal(|| true);
    let mut ollama_url = use_signal(|| "http://127.0.0.1:11434".to_string());
    let mut ollama_model = use_signal(|| "llama3.2".to_string());
    let mut lan_full_access = use_signal(|| false);
    let mut show_fps = use_signal(|| false);
    let mut app_rating = use_signal(|| 0u8);
    let mut saving_prefs = use_signal(|| false);
    let mut gesture_prefs = use_signal(load_gesture_prefs);
    let backup_url = api.backup_export_url();
    let api_prefs = api.clone();
    let theme_mode = theme.mode.read().clone();

    use_effect({
        let api = api.clone();
        move || {
            let api = api.clone();
            spawn(async move {
                if let Ok(res) = api.get_cloud_configs().await {
                    cloud_configs.set(Some(res.configs));
                }
                if let Ok(s) = api.get_settings().await {
                    vault_autosave.set(s.vault_autosave);
                    if !s.ollama_url.is_empty() {
                        ollama_url.set(s.ollama_url);
                    }
                    if !s.ollama_model.is_empty() {
                        ollama_model.set(s.ollama_model);
                    }
                    lan_full_access.set(s.lan_full_access);
                    show_fps.set(s.show_fps);
                    app_rating.set(s.app_rating);
                }
            });
        }
    });

    let health_snapshot = health_state.health.read().clone();

    rsx! {
        section { class: "workspace-page",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "Workspace Settings" }
                    p { "Configure appearance, inspect backend capabilities, storage directories, and Cloud/NAS links." }
                }
            }

            div { class: "settings-grid",
                section { class: "settings-card",
                    div { class: "setting-row",
                        div {
                            h2 { "Appearance" }
                            p { "Choose between Light, Obsidian Dark, or frosted sky-blue Glass theme." }
                        }
                        div { class: "segmented-control",
                            button {
                                class: if theme_mode == "light" { "selected" } else { "" },
                                onclick: move |_| theme.mode.set("light".to_string()),
                                Icon { kind: IconKind::Sun, size: 15 }
                                span { "Light" }
                            }
                            button {
                                class: if theme_mode == "dark" { "selected" } else { "" },
                                onclick: move |_| theme.mode.set("dark".to_string()),
                                Icon { kind: IconKind::Moon, size: 15 }
                                span { "Dark" }
                            }
                            button {
                                class: if theme_mode == "glass" { "selected" } else { "" },
                                onclick: move |_| theme.mode.set("glass".to_string()),
                                Icon { kind: IconKind::Eye, size: 15 }
                                span { "Glass" }
                            }
                        }
                    }
                }

                section { class: "settings-card",
                    div { class: "setting-header-row",
                        div {
                            h2 { "Gesture Shortcuts" }
                            p { "Choose what swipe and double-tap do in Gallery and the Video Player. Stored on this device only." }
                        }
                        button {
                            class: "button secondary sm",
                            r#type: "button",
                            onclick: move |_| {
                                let def = GesturePrefs::default();
                                save_gesture_prefs(&def);
                                gesture_prefs.set(def);
                                toast.success("Gesture shortcuts reset to defaults");
                            },
                            "Reset Defaults"
                        }
                    }
                    {
                        let gp = gesture_prefs();
                        rsx! {
                            div { class: "gesture-settings-grid",
                                div { class: "setting-row",
                                    div {
                                        strong { "Gallery swipe left / right" }
                                        p { class: "muted", "Switch to the next or previous photo, GIF, or video." }
                                    }
                                    select {
                                        class: "input gesture-setting-select",
                                        aria_label: "Gallery swipe action",
                                        value: "{gp.gallery_swipe}",
                                        onchange: move |e| {
                                            let mut next = gesture_prefs();
                                            next.gallery_swipe = e.value();
                                            next = next.normalized();
                                            save_gesture_prefs(&next);
                                            gesture_prefs.set(next);
                                        },
                                        option { value: "next_prev", "Next / Previous" }
                                        option { value: "off", "Disabled" }
                                    }
                                }
                                div { class: "setting-row",
                                    div {
                                        strong { "Gallery double-tap" }
                                        p { class: "muted", "Action when you double-tap a photo or video in Gallery." }
                                    }
                                    select {
                                        class: "input gesture-setting-select",
                                        aria_label: "Gallery double-tap action",
                                        value: "{gp.gallery_double_tap}",
                                        onchange: move |e| {
                                            let mut next = gesture_prefs();
                                            next.gallery_double_tap = e.value();
                                            next = next.normalized();
                                            save_gesture_prefs(&next);
                                            gesture_prefs.set(next);
                                        },
                                        option { value: "favorite", "Toggle favourite" }
                                        option { value: "controls", "Show / hide controls" }
                                        option { value: "off", "Disabled" }
                                    }
                                }
                                div { class: "setting-row",
                                    div {
                                        strong { "Video swipe left / right" }
                                        p { class: "muted", "Swipe horizontally to switch videos or scrub through the current one." }
                                    }
                                    select {
                                        class: "input gesture-setting-select",
                                        aria_label: "Video horizontal swipe action",
                                        value: "{gp.video_swipe_h}",
                                        onchange: move |e| {
                                            let mut next = gesture_prefs();
                                            next.video_swipe_h = e.value();
                                            next = next.normalized();
                                            save_gesture_prefs(&next);
                                            gesture_prefs.set(next);
                                        },
                                        option { value: "next_prev", "Next / Previous video" }
                                        option { value: "seek", "Seek forward / back" }
                                        option { value: "off", "Disabled" }
                                    }
                                }
                                div { class: "setting-row",
                                    div {
                                        strong { "Video swipe up / down" }
                                        p { class: "muted", "Drag vertically to adjust volume and/or screen brightness." }
                                    }
                                    select {
                                        class: "input gesture-setting-select",
                                        aria_label: "Video vertical swipe action",
                                        value: "{gp.video_swipe_v}",
                                        onchange: move |e| {
                                            let mut next = gesture_prefs();
                                            next.video_swipe_v = e.value();
                                            next = next.normalized();
                                            save_gesture_prefs(&next);
                                            gesture_prefs.set(next);
                                        },
                                        option { value: "volume_brightness", "Volume & brightness (left/right)" }
                                        option { value: "volume", "Volume only" }
                                        option { value: "brightness", "Brightness only" }
                                        option { value: "off", "Disabled" }
                                    }
                                }
                                div { class: "setting-row",
                                    div {
                                        strong { "Video double-tap" }
                                        p { class: "muted", "Action when you double-tap inside the video player." }
                                    }
                                    select {
                                        class: "input gesture-setting-select",
                                        aria_label: "Video double-tap action",
                                        value: "{gp.video_double_tap}",
                                        onchange: move |e| {
                                            let mut next = gesture_prefs();
                                            next.video_double_tap = e.value();
                                            next = next.normalized();
                                            save_gesture_prefs(&next);
                                            gesture_prefs.set(next);
                                        },
                                        option { value: "fullscreen", "Toggle fullscreen" }
                                        option { value: "play_pause", "Play / Pause" }
                                        option { value: "seek", "Seek ±10s / Play / Pause" }
                                        option { value: "off", "Disabled" }
                                    }
                                }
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
                                div { class: "storage-header-row",
                                    h3 { "Storage Directories" }
                                    div { class: "storage-header-actions",
                                        button {
                                            class: "button secondary sm",
                                            onclick: move |_| wizard.open.set(true),
                                            Icon { kind: IconKind::Folder, size: 14 }
                                            span { "Setup Wizard" }
                                        }
                                        if !editing_storage() {
                                            button {
                                                class: "button secondary sm",
                                                onclick: {
                                                    let cur_s = info.storage.clone();
                                                    move |_| {
                                                        storage_root.set(cur_s.workspace_root.clone());
                                                        storage_uploads.set(cur_s.uploads.clone());
                                                        storage_converted.set(cur_s.converted.clone());
                                                        storage_vault.set(cur_s.vault.clone());
                                                        editing_storage.set(true);
                                                    }
                                                },
                                                Icon { kind: IconKind::Edit, size: 14 }
                                                span { "Edit" }
                                            }
                                        }
                                    }
                                }
                                if editing_storage() {
                                    div { class: "storage-edit-panel",
                                        div { class: "pdf-field",
                                            label { class: "label", "Workspace Root Folder (auto-updates subfolders)" }
                                            div { class: "setup-path-row",
                                                input {
                                                    class: "input",
                                                    value: "{friendly_storage_path(&storage_root())}",
                                                    oninput: move |e| {
                                                        let val = e.value();
                                                        let raw = raw_storage_input(&val, &storage_root());
                                                        let clean = raw.trim_end_matches(['/', '\\']);
                                                        let sep = if clean.contains('/') && !clean.contains('\\') { "/" } else { "\\" };
                                                        if !clean.is_empty() {
                                                            storage_uploads.set(format!("{clean}{sep}uploads"));
                                                            storage_converted.set(format!("{clean}{sep}converted"));
                                                            storage_vault.set(format!("{clean}{sep}vault"));
                                                        }
                                                        storage_root.set(raw);
                                                    },
                                                }
                                                button {
                                                    class: "button secondary sm",
                                                    disabled: picking_folder(),
                                                    onclick: {
                                                        let api = api.clone();
                                                        move |_| {
                                                            let api = api.clone();
                                                            picking_folder.set(true);
                                                            spawn(async move {
                                                                if let Ok(res) = api.pick_folder().await {
                                                                    if !res.cancelled && !res.path.is_empty() {
                                                                        let clean = res.path.trim_end_matches(['/', '\\']).to_string();
                                                                        let sep = if clean.contains('/') && !clean.contains('\\') { "/" } else { "\\" };
                                                                        storage_root.set(clean.clone());
                                                                        storage_uploads.set(format!("{clean}{sep}uploads"));
                                                                        storage_converted.set(format!("{clean}{sep}converted"));
                                                                        storage_vault.set(format!("{clean}{sep}vault"));
                                                                    }
                                                                }
                                                                picking_folder.set(false);
                                                            });
                                                        }
                                                    },
                                                    Icon { kind: IconKind::Folder, size: 14 }
                                                    span { "Browse…" }
                                                }
                                            }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Uploads Folder" }
                                            input {
                                                class: "input",
                                                value: "{friendly_storage_path(&storage_uploads())}",
                                                oninput: move |e| {
                                                    let raw = raw_storage_input(&e.value(), &storage_uploads());
                                                    storage_uploads.set(raw);
                                                },
                                            }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Converted Folder" }
                                            input {
                                                class: "input",
                                                value: "{friendly_storage_path(&storage_converted())}",
                                                oninput: move |e| {
                                                    let raw = raw_storage_input(&e.value(), &storage_converted());
                                                    storage_converted.set(raw);
                                                },
                                            }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Vault Folder" }
                                            input {
                                                class: "input",
                                                value: "{friendly_storage_path(&storage_vault())}",
                                                oninput: move |e| {
                                                    let raw = raw_storage_input(&e.value(), &storage_vault());
                                                    storage_vault.set(raw);
                                                },
                                            }
                                        }
                                        div { class: "storage-edit-actions",
                                            button {
                                                class: "button secondary sm",
                                                onclick: move |_| editing_storage.set(false),
                                                "Cancel"
                                            }
                                            button {
                                                class: "button primary sm",
                                                disabled: saving_storage(),
                                                onclick: {
                                                    let api = api.clone();
                                                    let cur_perms = info.storage.permissions.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let req = StorageUpdateRequest {
                                                            workspace_root: storage_root(),
                                                            uploads: storage_uploads(),
                                                            converted: storage_converted(),
                                                            vault: storage_vault(),
                                                            create_missing: true,
                                                            setup_completed: true,
                                                            permissions: cur_perms.clone(),
                                                        };
                                                        saving_storage.set(true);
                                                        spawn(async move {
                                                            match api.update_storage(&req).await {
                                                                Ok(_) => {
                                                                    if let Ok(h) = api.health().await {
                                                                        health_state.health.set(Some(Ok(h)));
                                                                    }
                                                                    toast.success("Storage directories updated");
                                                                    editing_storage.set(false);
                                                                }
                                                                Err(err) => toast.error(err),
                                                            }
                                                            saving_storage.set(false);
                                                        });
                                                    }
                                                },
                                                Icon { kind: IconKind::Save, size: 14 }
                                                span { if saving_storage() { "Saving…" } else { "Save & Create Folders" } }
                                            }
                                        }
                                    }
                                } else {
                                    div { class: "storage-row",
                                        span { "Uploads" }
                                        code { title: "{friendly_storage_path(&info.storage.uploads)}", "{friendly_storage_path(&info.storage.uploads)}" }
                                    }
                                    div { class: "storage-row",
                                        span { "Converted" }
                                        code { title: "{friendly_storage_path(&info.storage.converted)}", "{friendly_storage_path(&info.storage.converted)}" }
                                    }
                                    div { class: "storage-row",
                                        span { "Vault" }
                                        code { title: "{friendly_storage_path(&info.storage.vault)}", "{friendly_storage_path(&info.storage.vault)}" }
                                    }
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
                            h2 { "Preferences, Local AI & Full Backup" }
                            p { "SQLite-persisted app settings, local Ollama RAG endpoint, and one-click workspace ZIP backup." }
                        }
                        a {
                            class: "button primary sm",
                            href: "{backup_url}",
                            download: "FastMojo_Full_Backup.zip",
                            "Download Full Backup (.zip)"
                        }
                    }

                    div { class: "stack-gap-sm", style: "margin-top: 12px;",
                        div { class: "setting-row",
                            div {
                                strong { "Vault Autosave" }
                                p { class: "muted", "Automatically persist note edits in Knowledge Vault." }
                            }
                            button {
                                class: if vault_autosave() { "button primary sm" } else { "button secondary sm" },
                                onclick: move |_| vault_autosave.set(!vault_autosave()),
                                if vault_autosave() { "Enabled" } else { "Disabled" }
                            }
                        }
                        div { class: "setting-row",
                            label { class: "field-label", "Ollama URL" }
                            input {
                                class: "field-input",
                                value: "{ollama_url}",
                                oninput: move |e| ollama_url.set(e.value()),
                            }
                        }
                        div { class: "setting-row",
                            label { class: "field-label", "Ollama Model" }
                            input {
                                class: "field-input",
                                value: "{ollama_model}",
                                oninput: move |e| ollama_model.set(e.value()),
                            }
                        }
                        div { class: "setting-row",
                            div {
                                strong { "Allow Full Workspace Over Wi-Fi / LAN" }
                                p { class: "muted", "Off (recommended on Desktop): Wi-Fi guests can access only shared Wireless Cast & Movie Party streams, keeping Vault, Convert, and Settings private on this PC." }
                            }
                            button {
                                class: if lan_full_access() { "button primary sm" } else { "button secondary sm" },
                                onclick: move |_| lan_full_access.set(!lan_full_access()),
                                if lan_full_access() { "Full LAN Open" } else { "Stream / Party Only" }
                            }
                        }
                        div { class: "setting-row",
                            div {
                                strong { "Show Live FPS in Video Player" }
                                p { class: "muted", "Display a genuine measured frames-per-second counter in the top-right corner of the Theatre video player (right side)." }
                            }
                            button {
                                class: if show_fps() { "button primary sm" } else { "button secondary sm" },
                                onclick: move |_| {
                                    let next = !show_fps();
                                    show_fps.set(next);
                                    let _ = document::eval(&format!(
                                        "localStorage.setItem('fma_show_fps', '{}');",
                                        if next { "1" } else { "0" }
                                    ));
                                    if next {
                                        toast.success("Live FPS overlay enabled");
                                    } else {
                                        toast.info("Live FPS overlay disabled");
                                    }
                                },
                                if show_fps() { "Enabled" } else { "Disabled" }
                            }
                        }
                        div { style: "display: flex; justify-content: flex-end;",
                            button {
                                class: "button secondary sm",
                                disabled: saving_prefs(),
                                onclick: {
                                    let api = api_prefs.clone();
                                    move |_| {
                                        let api = api.clone();
                                        let patch = serde_json::json!({
                                            "vault_autosave": vault_autosave(),
                                            "ollama_url": ollama_url(),
                                            "ollama_model": ollama_model(),
                                            "lan_full_access": lan_full_access(),
                                            "show_fps": show_fps(),
                                        });
                                        saving_prefs.set(true);
                                        spawn(async move {
                                            match api.patch_settings(&patch).await {
                                                Ok(_) => toast.success("Preferences saved to SQLite"),
                                                Err(err) => toast.error(err),
                                            }
                                            saving_prefs.set(false);
                                        });
                                    }
                                },
                                if saving_prefs() { "Saving…" } else { "Save Preferences" }
                            }
                        }
                    }
                }

                section { class: "settings-card",
                    div { class: "setting-header-row",
                        div {
                            h2 { "Rate & Support FastMojoApp" }
                            p { "Enjoying FastMojoApp? Save a quick star rating locally or star the repository on GitHub." }
                        }
                        if app_rating() > 0 {
                            span { class: "badge badge-success", "Your Rating: {app_rating()}/5 ★" }
                        }
                    }

                    div { class: "stack-gap-sm", style: "margin-top: 12px;",
                        div { style: "display: flex; align-items: center; gap: 8px; flex-wrap: wrap;",
                            for star in 1u8..=5u8 {
                                {
                                    let is_lit = app_rating() >= star;
                                    let api_rate = api_prefs.clone();
                                    rsx! {
                                        button {
                                            key: "rate-{star}",
                                            class: if is_lit { "button primary sm" } else { "button secondary sm" },
                                            title: "Rate {star} out of 5 stars",
                                            onclick: move |_| {
                                                app_rating.set(star);
                                                let api = api_rate.clone();
                                                spawn(async move {
                                                    let patch = serde_json::json!({ "app_rating": star });
                                                    match api.patch_settings(&patch).await {
                                                        Ok(_) => toast.success(format!("Thanks for rating FastMojoApp {star}/5 ★!")),
                                                        Err(err) => toast.error(err),
                                                    }
                                                });
                                            },
                                            "{star} ★"
                                        }
                                    }
                                }
                            }
                        }
                        div { style: "display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-top: 6px;",
                            a {
                                class: "button primary sm",
                                href: "https://github.com/Jayanth0721/FastMojoApp-FMA",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "⭐ Star on GitHub"
                            }
                            a {
                                class: "button secondary sm",
                                href: "https://github.com/signup",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "No GitHub Account? Sign Up Free"
                            }
                        }
                        p { class: "muted",
                            "New to GitHub? 1) Click 'Sign Up Free' (takes ~1 minute with email), then 2) open the repo link and click the ⭐ Star button at the top right."
                        }
                    }
                }

                section { class: "settings-card",
                    {
                        let logs_now = toast.logs_snapshot();
                        let logs_count = logs_now.len();
                        let logs_for_copy = logs_now.clone();
                        rsx! {
                            div { class: "setting-header-row",
                                div {
                                    h2 { "Diagnostics Log" }
                                    p { "Local-only session events and errors ({logs_count} / 200). Never uploaded." }
                                }
                                div { style: "display: flex; align-items: center; gap: 8px; flex-wrap: wrap;",
                                    button {
                                        class: "button secondary sm",
                                        r#type: "button",
                                        disabled: logs_count == 0,
                                        onclick: move |_| {
                                            let mut text = String::new();
                                            for entry in logs_for_copy.iter().rev() {
                                                let lvl = match entry.level {
                                                    crate::components::toast::ToastLevel::Error => "ERROR",
                                                    crate::components::toast::ToastLevel::Success => "OK",
                                                    crate::components::toast::ToastLevel::Info => "INFO",
                                                };
                                                text.push_str(&format!("[#{} {lvl}] {}\n", entry.id, entry.text));
                                            }
                                            let json = serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".to_string());
                                            let js = format!("if (navigator.clipboard && navigator.clipboard.writeText) {{ navigator.clipboard.writeText({json}).catch(()=>{{}}); }}");
                                            spawn(async move {
                                                let _ = document::eval(&js).await;
                                            });
                                            toast.success("Copied diagnostics log");
                                        },
                                        "Copy Log"
                                    }
                                    button {
                                        class: "button secondary sm",
                                        r#type: "button",
                                        disabled: logs_count == 0,
                                        onclick: move |_| toast.clear_logs(),
                                        "Clear"
                                    }
                                }
                            }
                            if logs_now.is_empty() {
                                p { class: "muted", style: "margin: 12px 0 0; font-size: 0.84rem;", "No events recorded in this session yet." }
                            } else {
                                div {
                                    style: "margin-top: 12px; max-height: 220px; overflow-y: auto; border: 1px solid var(--border-subtle); border-radius: var(--radius-md); background: rgba(0, 0, 0, 0.22); padding: 10px 12px; font-family: var(--font-mono); font-size: 0.78rem; line-height: 1.5; display: flex; flex-direction: column; gap: 4px;",
                                    for entry in logs_now.iter().rev() {
                                        {
                                            let (lvl, color) = match entry.level {
                                                crate::components::toast::ToastLevel::Error => ("ERROR", "#f87171"),
                                                crate::components::toast::ToastLevel::Success => ("OK", "#4ade80"),
                                                crate::components::toast::ToastLevel::Info => ("INFO", "#93c5fd"),
                                            };
                                            rsx! {
                                                div { key: "diaglog-{entry.id}", style: "word-break: break-word;",
                                                    span { style: "color: {color}; font-weight: 700; margin-right: 8px;", "[#{entry.id} {lvl}]" }
                                                    span { style: "color: var(--text-primary);", "{entry.text}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                section { class: "settings-card",
                    div { class: "setting-header-row",
                        div {
                            h2 { "About FastMojoApp" }
                            p { "Fast, offline software for the files you already own." }
                        }
                        div { style: "display: flex; align-items: center; gap: 8px; flex-wrap: wrap;",
                            span { style: "font-size: 0.82rem; color: var(--text-muted); font-weight: 500;", "v0.9.103 • AGPL-3.0 Open Source" }
                            button {
                                class: "button secondary sm",
                                disabled: checking_update(),
                                onclick: move |_| {
                                    let api = api_update_btn.clone();
                                    checking_update.set(true);
                                    spawn(async move {
                                        match api.check_update().await {
                                            Ok(res) if res.checked_ok => {
                                                stamp_last_check(now_epoch_ms());
                                                if res.update_available {
                                                    update_state.available.set(Some(res));
                                                    update_state.open.set(true);
                                                } else {
                                                    toast.success(format!(
                                                        "You're on the latest version (v{})",
                                                        res.current_version
                                                    ));
                                                }
                                            }
                                            _ => toast.error("Offline — could not check for updates"),
                                        }
                                        checking_update.set(false);
                                    });
                                },
                                Icon { kind: IconKind::Refresh, size: 14 }
                                span { if checking_update() { "Checking…" } else { "Check for Updates" } }
                            }
                        }
                    }

                    p { style: "margin: 14px 0 0; font-size: 0.92rem; line-height: 1.6; color: var(--text-secondary); max-width: 72ch;",
                        "FastMojoApp brings media playback, file browsing, document conversion, and local notes into one app. Everything runs on your phone or PC — no accounts, no uploads, and no tracking."
                    }

                    div { class: "about-grid", style: "display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 12px; margin-top: 16px;",
                        div { class: "diag-item",
                            span { class: "diag-label", "Files & Media" }
                            span { style: "font-size: 0.86rem; font-weight: 500; color: var(--text-primary); line-height: 1.45;", "Browse device storage, play local video and audio, cast on Wi-Fi, or watch together." }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Documents & Convert" }
                            span { style: "font-size: 0.86rem; font-weight: 500; color: var(--text-primary); line-height: 1.45;", "View PDFs, Office files, and convert documents, images, and media offline." }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Built With" }
                            span { style: "font-size: 0.86rem; font-weight: 500; color: var(--text-primary); line-height: 1.45;", "Rust & Dioxus UI, native Android core-rs, FastAPI desktop backend, and FFmpeg." }
                        }
                        div { class: "diag-item",
                            span { class: "diag-label", "Privacy & Open Source" }
                            span { style: "font-size: 0.86rem; font-weight: 500; color: var(--accent-emerald); line-height: 1.45;", "Local-only by design. Released under GNU AGPL-3.0." }
                        }
                    }

                    div { style: "margin-top: 16px; padding: 14px; background: rgba(255, 255, 255, 0.03); border: 1px solid var(--border-subtle); border-radius: var(--radius-md); font-size: 0.84rem; color: var(--text-secondary); line-height: 1.5;",
                        p { style: "margin: 0 0 6px 0;",
                            strong { style: "color: var(--text-primary);", "License & Source Code: " }
                            "Licensed under GNU AGPL-3.0. FastMojoApp is open source on "
                            a {
                                href: "https://github.com/Jayanth0721/FastMojoApp-FMA",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "GitHub"
                            }
                            " — we welcome your contributions, bug reports, and ideas. "
                            a {
                                href: "https://github.com/Jayanth0721/FastMojoApp-FMA/blob/main/LICENSE",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "AGPL-3.0 License"
                            }
                            " • "
                            a {
                                href: "https://github.com/Jayanth0721/FastMojoApp-FMA/blob/main/THIRD_PARTY_NOTICES.md",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "Third-Party Notices"
                            }
                        }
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
