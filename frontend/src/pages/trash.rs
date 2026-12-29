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

#[component]
pub fn Trash() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut items = use_signal(Vec::<FsTrashItem>::new);
    let mut total_bytes = use_signal(|| 0u64);
    let mut loading = use_signal(|| true);
    let mut busy = use_signal(|| false);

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

    rsx! {
        section { class: "tutorial-workspace",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    div { class: "fs-title-inline",
                        h1 { "Trash" }
                        span { class: "fs-title-count",
                            if count == 1 {
                                "1 item · {fmt_bytes(bytes)}"
                            } else {
                                "{count} items · {fmt_bytes(bytes)}"
                            }
                        }
                    }
                    p { "Items deleted from File Manager can be restored or permanently emptied." }
                }
                div { class: "workspace-hero-actions",
                    Link {
                        class: "btn-secondary",
                        to: Route::Files {},
                        Icon { kind: IconKind::Folder, size: 16 }
                        span { "File Manager" }
                    }
                    button {
                        class: "btn-secondary",
                        r#type: "button",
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
                        Icon { kind: IconKind::Refresh, size: 16 }
                        span { "Refresh" }
                    }
                    if count > 0 {
                        button {
                            class: "btn-primary",
                            r#type: "button",
                            style: "background: var(--danger, #dc2626);",
                            disabled: busy(),
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let api = api.clone();
                                    busy.set(true);
                                    spawn(async move {
                                        match api.fs_trash_empty().await {
                                            Ok(_) => {
                                                toast.success("Trash emptied");
                                                items.set(Vec::new());
                                                total_bytes.set(0);
                                            }
                                            Err(err) => toast.error(err),
                                        }
                                        busy.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Trash, size: 16 }
                            span { "Empty Trash" }
                        }
                    }
                }
            }

            div { class: "tool-panel", style: "gap: 12px;",
                if loading() {
                    div { class: "empty-panel",
                        p { "Loading Trash…" }
                    }
                } else if list.is_empty() {
                    div { class: "empty-panel",
                        Icon { kind: IconKind::Trash, size: 32 }
                        p { "Trash is empty." }
                    }
                } else {
                    div { class: "history-list",
                        for it in list {
                            {
                                let stored = it.stored.clone();
                                let name = it.name.clone();
                                let orig = it.original_path.clone();
                                let size_str = fmt_bytes(it.size);
                                let icon_k = if it.is_dir { IconKind::Folder } else { IconKind::File };
                                rsx! {
                                    div { key: "{stored}", class: "history-item",
                                        div { class: "history-info", style: "min-width: 0; flex: 1;",
                                            Icon { kind: icon_k, size: 18 }
                                            div { style: "min-width: 0; overflow: hidden;",
                                                div { class: "history-name", title: "{name}", "{name}" }
                                                div { class: "history-meta",
                                                    if !orig.is_empty() {
                                                        "{size_str} · {orig}"
                                                    } else {
                                                        "{size_str}"
                                                    }
                                                }
                                            }
                                        }
                                        div { class: "history-actions", style: "flex-shrink: 0;",
                                            button {
                                                class: "btn-secondary",
                                                r#type: "button",
                                                disabled: busy(),
                                                onclick: {
                                                    let api = api.clone();
                                                    let st = stored.clone();
                                                    let nm = name.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let st = st.clone();
                                                        let nm = nm.clone();
                                                        busy.set(true);
                                                        spawn(async move {
                                                            match api.fs_trash_restore(&st).await {
                                                                Ok(_) => {
                                                                    toast.success(format!("Restored {nm}"));
                                                                    if let Ok(resp) = api.fs_trash_list().await {
                                                                        total_bytes.set(resp.total_bytes);
                                                                        items.set(resp.items);
                                                                    }
                                                                }
                                                                Err(err) => toast.error(err),
                                                            }
                                                            busy.set(false);
                                                        });
                                                    }
                                                },
                                                Icon { kind: IconKind::Refresh, size: 14 }
                                                span { "Restore" }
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
