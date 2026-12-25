use dioxus::prelude::*;

use crate::api::types::{StoragePermissions, StorageUpdateRequest};
use crate::api::use_api_client;
use crate::app::{BackendHealthState, SetupWizardState};
use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::path_display::{friendly_storage_path, raw_storage_input};

#[component]
pub fn SetupWizardModal() -> Element {
    let mut wizard = use_context::<SetupWizardState>();
    let mut health_state = use_context::<BackendHealthState>();
    let api = use_api_client();
    let mut toast = use_toast();

    let mut step = use_signal(|| 1u8);
    let mut root_dir = use_signal(String::new);
    let mut uploads_dir = use_signal(String::new);
    let mut converted_dir = use_signal(String::new);
    let mut vault_dir = use_signal(String::new);
    let mut custom_subfolders = use_signal(|| false);
    let mut create_missing = use_signal(|| true);
    let mut perms = use_signal(StoragePermissions::default);
    let mut busy = use_signal(|| false);
    let mut picking = use_signal(|| false);

    // Pre-fill active project directory whenever opened
    use_effect(move || {
        if !wizard.open.read().clone() {
            return;
        }
        step.set(1);
        if let Some(Ok(ref h)) = *health_state.health.read() {
            let root = if h.storage.workspace_root.is_empty() {
                h.storage
                    .uploads
                    .rsplit_once(['/', '\\'])
                    .map(|(p, _)| p.to_string())
                    .unwrap_or_default()
            } else {
                h.storage.workspace_root.clone()
            };
            root_dir.set(root);
            uploads_dir.set(h.storage.uploads.clone());
            converted_dir.set(h.storage.converted.clone());
            vault_dir.set(h.storage.vault.clone());
            perms.set(h.storage.permissions.clone());
        }
    });

    if !*wizard.open.read() {
        return rsx! {};
    }

    let root_val = root_dir();
    let sep = if root_val.contains('/') && !root_val.contains('\\') {
        "/"
    } else {
        "\\"
    };
    let clean_root = root_val.trim_end_matches(['/', '\\']).to_string();
    let resolved_uploads = if custom_subfolders() && !uploads_dir().trim().is_empty() {
        uploads_dir()
    } else {
        format!("{clean_root}{sep}uploads")
    };
    let resolved_converted = if custom_subfolders() && !converted_dir().trim().is_empty() {
        converted_dir()
    } else {
        format!("{clean_root}{sep}converted")
    };
    let resolved_vault = if custom_subfolders() && !vault_dir().trim().is_empty() {
        vault_dir()
    } else {
        format!("{clean_root}{sep}vault")
    };

    let p = perms();

    rsx! {
        div {
            class: "modal-backdrop setup-wizard-backdrop",
            role: "dialog",
            aria_modal: "true",
            aria_labelledby: "setup-wizard-heading",
            div {
                class: "modal-dialog setup-wizard-dialog",
                onclick: move |e| e.stop_propagation(),
                div { class: "modal-header",
                    div { class: "setup-wizard-title",
                        Icon { kind: IconKind::Folder, size: 18 }
                        div {
                            h3 { id: "setup-wizard-heading", "FastMojo Workspace & Storage Setup" }
                            span { class: "setup-step-tag", "Step {step()} of 3" }
                        }
                    }
                    button {
                        class: "icon-button sm",
                        r#type: "button",
                        title: "Skip setup for now",
                        aria_label: "Skip setup for now",
                        onclick: move |_| wizard.open.set(false),
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }

                // Step Progress Strip
                div { class: "setup-progress-strip", role: "list", aria_label: "Setup steps",
                    for &(idx, title) in &[(1u8, "Destination Folder"), (2u8, "Details & Permissions"), (3u8, "Ready to Initialize")] {
                        div {
                            key: "{idx}",
                            role: "listitem",
                            aria_current: if step() == idx { "step" } else { "" },
                            class: if step() == idx { "setup-step-pill active" } else if step() > idx { "setup-step-pill done" } else { "setup-step-pill" },
                            span { class: "setup-step-num", "{idx}" }
                            span { class: "setup-step-label", "{title}" }
                        }
                    }
                }

                div { class: "modal-body setup-wizard-body",
                    if step() == 1 {
                        p { class: "setup-lead",
                            "Select where FastMojoApp stores uploaded media, converted documents, and local Markdown vault notes. You can keep the active project folder or choose any custom folder on your computer."
                        }
                        div { class: "blueprint-wizard-strip",
                            BlueprintGraphic { kind: BlueprintKind::StorageTree }
                        }
                        div { class: "setup-field-group",
                            label { class: "label", r#for: "setup-workspace-root", "Workspace Destination Folder" }
                            div { class: "setup-path-row",
                                input {
                                    id: "setup-workspace-root",
                                    class: "input",
                                    value: "{friendly_storage_path(&root_dir())}",
                                    oninput: move |e| {
                                        let raw = raw_storage_input(&e.value(), &root_dir());
                                        root_dir.set(raw);
                                    },
                                    placeholder: "e.g. C:\\Users\\You\\FastMojoData",
                                }
                                button {
                                    class: "button secondary sm",
                                    disabled: picking(),
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            let api = api.clone();
                                            picking.set(true);
                                            spawn(async move {
                                                match api.pick_folder().await {
                                                    Ok(res) if !res.cancelled && !res.path.is_empty() => {
                                                        root_dir.set(res.path);
                                                    }
                                                    Ok(_) => {}
                                                    Err(err) => toast.error(err),
                                                }
                                                picking.set(false);
                                            });
                                        }
                                    },
                                    Icon { kind: IconKind::Folder, size: 14 }
                                    span { if picking() { "Opening…" } else { "Browse…" } }
                                }
                            }
                        }

                        div { class: "setup-preview-paths",
                            div { class: "storage-row",
                                span { "Uploads" }
                                code { "{friendly_storage_path(&resolved_uploads)}" }
                            }
                            div { class: "storage-row",
                                span { "Converted" }
                                code { "{friendly_storage_path(&resolved_converted)}" }
                            }
                            div { class: "storage-row",
                                span { "Vault" }
                                code { "{friendly_storage_path(&resolved_vault)}" }
                            }
                        }

                        label { class: "pdf-toggle-check",
                            input {
                                r#type: "checkbox",
                                checked: custom_subfolders(),
                                onchange: move |e| custom_subfolders.set(e.checked()),
                            }
                            span { "Customize individual Uploads / Converted / Vault folders separately" }
                        }

                        if custom_subfolders() {
                            div { class: "setup-custom-subgrid",
                                div {
                                    label { class: "label", "Uploads Folder" }
                                    input {
                                        class: "input",
                                        value: "{friendly_storage_path(&uploads_dir())}",
                                        oninput: move |e| {
                                            let raw = raw_storage_input(&e.value(), &uploads_dir());
                                            uploads_dir.set(raw);
                                        },
                                    }
                                }
                                div {
                                    label { class: "label", "Converted Folder" }
                                    input {
                                        class: "input",
                                        value: "{friendly_storage_path(&converted_dir())}",
                                        oninput: move |e| {
                                            let raw = raw_storage_input(&e.value(), &converted_dir());
                                            converted_dir.set(raw);
                                        },
                                    }
                                }
                                div {
                                    label { class: "label", "Vault Folder" }
                                    input {
                                        class: "input",
                                        value: "{friendly_storage_path(&vault_dir())}",
                                        oninput: move |e| {
                                            let raw = raw_storage_input(&e.value(), &vault_dir());
                                            vault_dir.set(raw);
                                        },
                                    }
                                }
                            }
                        }

                        label { class: "pdf-toggle-check",
                            input {
                                r#type: "checkbox",
                                checked: create_missing(),
                                onchange: move |e| create_missing.set(e.checked()),
                            }
                            span { "Create missing folders automatically in destination path" }
                        }
                    } else if step() == 2 {
                        p { class: "setup-lead",
                            "Review local permissions and workspace components (you can change these anytime in Settings):"
                        }
                        div { class: "setup-perm-list",
                            label { class: "setup-perm-card",
                                input {
                                    r#type: "checkbox",
                                    checked: p.local_storage,
                                    onchange: move |e| {
                                        let mut cur = perms();
                                        cur.local_storage = e.checked();
                                        perms.set(cur);
                                    },
                                }
                                div {
                                    strong { "Local Disk Storage Permission" }
                                    p { "Allow FastMojoApp to create and read/write media, converted files, and vault notes in the selected folders." }
                                }
                            }
                            label { class: "setup-perm-card",
                                input {
                                    r#type: "checkbox",
                                    checked: p.media_library,
                                    onchange: move |e| {
                                        let mut cur = perms();
                                        cur.media_library = e.checked();
                                        perms.set(cur);
                                    },
                                }
                                div {
                                    strong { "Media Library & Direct Streaming" }
                                    p { "Index local/server videos, audio (MP3, WAV, FLAC, M4A, MP4A), and photos with metadata inspection." }
                                }
                            }
                            label { class: "setup-perm-card",
                                input {
                                    r#type: "checkbox",
                                    checked: p.pdf_studio,
                                    onchange: move |e| {
                                        let mut cur = perms();
                                        cur.pdf_studio = e.checked();
                                        perms.set(cur);
                                    },
                                }
                                div {
                                    strong { "File & PDF Studio + Offline OCR" }
                                    p { "Process documents, PNG/JPG images, audio/video formats, e-signatures, and OCR completely offline." }
                                }
                            }
                            label { class: "setup-perm-card",
                                input {
                                    r#type: "checkbox",
                                    checked: p.knowledge_vault,
                                    onchange: move |e| {
                                        let mut cur = perms();
                                        cur.knowledge_vault = e.checked();
                                        perms.set(cur);
                                    },
                                }
                                div {
                                    strong { "Knowledge Vault & Quick Notes" }
                                    p { "Store Markdown (.md), plain-text (.txt), and Keep-style quick notes in your Vault folder." }
                                }
                            }
                        }
                    } else {
                        p { class: "setup-lead",
                            "Ready to initialize FastMojoApp with these settings:"
                        }
                        div { class: "setup-preview-paths",
                            div { class: "storage-row",
                                span { "Workspace Root" }
                                code { "{friendly_storage_path(&clean_root)}" }
                            }
                            div { class: "storage-row",
                                span { "Uploads" }
                                code { "{friendly_storage_path(&resolved_uploads)}" }
                            }
                            div { class: "storage-row",
                                span { "Converted" }
                                code { "{friendly_storage_path(&resolved_converted)}" }
                            }
                            div { class: "storage-row",
                                span { "Vault" }
                                code { "{friendly_storage_path(&resolved_vault)}" }
                            }
                            div { class: "storage-row",
                                span { "Auto-Create Folders" }
                                code { if create_missing() { "Enabled" } else { "Existing only" } }
                            }
                        }
                    }
                }

                div { class: "modal-footer setup-wizard-footer",
                    div {
                        if step() > 1 {
                            button {
                                class: "button secondary sm",
                                onclick: move |_| step.set(step() - 1),
                                "← Back"
                            }
                        } else {
                            button {
                                class: "btn-ghost sm setup-skip-btn",
                                r#type: "button",
                                aria_label: "Use current project folder and skip setup",
                                onclick: {
                                    let api = api.clone();
                                    let req_root = clean_root.clone();
                                    let req_u = resolved_uploads.clone();
                                    let req_c = resolved_converted.clone();
                                    let req_v = resolved_vault.clone();
                                    let perms_val = p.clone();
                                    move |_| {
                                        let api = api.clone();
                                        let req = StorageUpdateRequest {
                                            workspace_root: req_root.clone(),
                                            uploads: req_u.clone(),
                                            converted: req_c.clone(),
                                            vault: req_v.clone(),
                                            create_missing: true,
                                            setup_completed: true,
                                            permissions: perms_val.clone(),
                                        };
                                        spawn(async move {
                                            if api.update_storage(&req).await.is_ok() {
                                                if let Ok(h) = api.health().await {
                                                    health_state.health.set(Some(Ok(h)));
                                                }
                                            }
                                            wizard.open.set(false);
                                        });
                                    }
                                },
                                "Skip (Use Default)"
                            }
                        }
                    }
                    div { style: "display: flex; gap: 8px;",
                        if step() < 3 {
                            button {
                                class: "button primary sm",
                                disabled: clean_root.is_empty(),
                                onclick: move |_| step.set(step() + 1),
                                "Next →"
                            }
                        } else {
                            button {
                                class: "button primary sm",
                                disabled: busy() || clean_root.is_empty(),
                                onclick: {
                                    let api = api.clone();
                                    let req_root = clean_root.clone();
                                    let req_u = resolved_uploads.clone();
                                    let req_c = resolved_converted.clone();
                                    let req_v = resolved_vault.clone();
                                    let perms_val = p.clone();
                                    let cm = create_missing();
                                    move |_| {
                                        let api = api.clone();
                                        let req = StorageUpdateRequest {
                                            workspace_root: req_root.clone(),
                                            uploads: req_u.clone(),
                                            converted: req_c.clone(),
                                            vault: req_v.clone(),
                                            create_missing: cm,
                                            setup_completed: true,
                                            permissions: perms_val.clone(),
                                        };
                                        busy.set(true);
                                        spawn(async move {
                                            match api.update_storage(&req).await {
                                                Ok(_) => {
                                                    if let Ok(h) = api.health().await {
                                                        health_state.health.set(Some(Ok(h)));
                                                    }
                                                    toast.success("Workspace storage configured");
                                                    wizard.open.set(false);
                                                }
                                                Err(err) => toast.error(err),
                                            }
                                            busy.set(false);
                                        });
                                    }
                                },
                                Icon { kind: IconKind::Check, size: 15 }
                                span { if busy() { "Creating Folders…" } else { "Confirm & Finish" } }
                            }
                        }
                    }
                }
            }
        }
    }
}
