use dioxus::prelude::*;

use crate::api::types::{
    ConvertedFile, LocalFolderItem, LocalMediaFolder, TransferCreateResponse, TransferFileEntry,
    VaultItem,
};
use crate::api::{use_api_client, MediaFile};
use crate::app::{HandoffState, Route};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[derive(Clone, Copy, PartialEq)]
enum FileTab {
    All,
    Media,
    Converted,
    Vault,
    Folders,
    Large,
}

#[derive(Clone, PartialEq)]
struct WorkspaceFileRow {
    id: String,
    name: String,
    area: &'static str, // "Media" | "Converted" | "Vault"
    size: u64,
    ext: String,
    vault_path: String,
}

fn format_bytes(bytes: u64) -> String {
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

fn flatten_vault(items: &[VaultItem], out: &mut Vec<WorkspaceFileRow>) {
    for it in items {
        if it.item_type == "file" {
            let ext = it.name.rsplit('.').next().unwrap_or("MD").to_uppercase();
            let approx_size = it.content.as_ref().map(|c| c.len() as u64).unwrap_or(0);
            out.push(WorkspaceFileRow {
                id: format!("v:{}", it.path),
                name: it.name.clone(),
                area: "Vault",
                size: approx_size,
                ext,
                vault_path: it.path.clone(),
            });
        } else if let Some(ref children) = it.children {
            flatten_vault(children, out);
        }
    }
}

fn append_media_rows(files: &[MediaFile], out: &mut Vec<WorkspaceFileRow>) {
    for f in files {
        let ext = f.name.rsplit('.').next().unwrap_or("FILE").to_uppercase();
        out.push(WorkspaceFileRow {
            id: format!("m:{}", f.name),
            name: f.name.clone(),
            area: "Media",
            size: f.size,
            ext,
            vault_path: String::new(),
        });
    }
}

fn append_converted_rows(files: &[ConvertedFile], out: &mut Vec<WorkspaceFileRow>) {
    for f in files {
        let ext = f.filename.rsplit('.').next().unwrap_or("OUT").to_uppercase();
        out.push(WorkspaceFileRow {
            id: format!("c:{}", f.filename),
            name: f.filename.clone(),
            area: "Converted",
            size: f.size,
            ext,
            vault_path: String::new(),
        });
    }
}

#[component]
pub fn Files() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let mut handoff = use_context::<HandoffState>();
    let nav = use_navigator();

    let mut active_tab = use_signal(|| FileTab::All);
    let mut query = use_signal(String::new);
    let mut loading = use_signal(|| true);
    let mut refresh_nonce = use_signal(|| 0u32);

    let mut media_rows = use_signal(Vec::<WorkspaceFileRow>::new);
    let mut converted_rows = use_signal(Vec::<WorkspaceFileRow>::new);
    let mut vault_rows = use_signal(Vec::<WorkspaceFileRow>::new);
    let mut folders = use_signal(Vec::<LocalMediaFolder>::new);
    let mut active_folder = use_signal(|| Option::<(String, String)>::None);
    let mut folder_items = use_signal(Vec::<LocalFolderItem>::new);
    let mut folder_items_loading = use_signal(|| false);

    let mut transfer_open = use_signal(|| false);
    let mut transfer_busy = use_signal(|| false);
    let mut transfer_session = use_signal(|| Option::<TransferCreateResponse>::None);
    let mut transfer_files = use_signal(Vec::<TransferFileEntry>::new);

    let api_load = api.clone();
    use_effect(move || {
        let _tick = refresh_nonce();
        let api = api_load.clone();
        loading.set(true);
        spawn(async move {
            let mut m_out = Vec::new();
            if let Ok(ml) = api.list_media().await {
                append_media_rows(&ml.video, &mut m_out);
                append_media_rows(&ml.audio, &mut m_out);
                append_media_rows(&ml.image, &mut m_out);
            }
            media_rows.set(m_out);

            let mut c_out = Vec::new();
            if let Ok(conv) = api.list_converted().await {
                append_converted_rows(&conv.files, &mut c_out);
            }
            converted_rows.set(c_out);

            let mut v_out = Vec::new();
            if let Ok(v) = api.list_vault().await {
                flatten_vault(&v, &mut v_out);
            }
            vault_rows.set(v_out);

            if let Ok(lf) = api.list_local_folders().await {
                folders.set(lf.folders);
            }
            loading.set(false);
        });
    });

    let media_bytes: u64 = media_rows.read().iter().map(|r| r.size).sum();
    let converted_bytes: u64 = converted_rows.read().iter().map(|r| r.size).sum();
    let total_bytes = media_bytes + converted_bytes;
    let total_count = media_rows.read().len() + converted_rows.read().len() + vault_rows.read().len();

    let mut combined: Vec<WorkspaceFileRow> = Vec::with_capacity(total_count);
    combined.extend(media_rows.read().iter().cloned());
    combined.extend(converted_rows.read().iter().cloned());
    combined.extend(vault_rows.read().iter().cloned());

    let q_lower = query.read().trim().to_lowercase();
    let large_count = combined.iter().filter(|r| r.size >= 50 * 1024 * 1024).count();

    let filtered_rows: Vec<WorkspaceFileRow> = combined
        .into_iter()
        .filter(|r| {
            let matches_tab = match active_tab() {
                FileTab::All => true,
                FileTab::Media => r.area == "Media",
                FileTab::Converted => r.area == "Converted",
                FileTab::Vault => r.area == "Vault",
                FileTab::Large => r.size >= 50 * 1024 * 1024,
                FileTab::Folders => false,
            };
            matches_tab && (q_lower.is_empty() || r.name.to_lowercase().contains(&q_lower))
        })
        .collect();

    let folders_filtered: Vec<LocalMediaFolder> = folders
        .read()
        .iter()
        .filter(|f| q_lower.is_empty() || f.name.to_lowercase().contains(&q_lower))
        .cloned()
        .collect();

    rsx! {
        section { class: "workspace-page",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "File Manager" }
                    p { "Browse workspace uploads, converted outputs, Vault notes, device folders, and Wi-Fi transfers." }
                }
                div { class: "workspace-hero-actions",
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                let api = api.clone();
                                spawn(async move {
                                    match api.pick_folder().await {
                                        Ok(picked) if picked.success && !picked.cancelled && !picked.path.trim().is_empty() => {
                                            match api.add_local_media_root(picked.path.trim()).await {
                                                Ok(res) => {
                                                    folders.set(res.folders);
                                                    active_tab.set(FileTab::Folders);
                                                    toast.success("Folder added to File Manager");
                                                }
                                                Err(err) => toast.error(err),
                                            }
                                        }
                                        Ok(picked) if !picked.cancelled => {
                                            toast.info(picked.error.unwrap_or_else(|| "Folder picker unavailable".to_string()));
                                        }
                                        Ok(_) => {}
                                        Err(err) => toast.error(err),
                                    }
                                });
                            }
                        },
                        Icon { kind: IconKind::Folder, size: 16 }
                        span { "+ Add Folder" }
                    }
                    button {
                        class: "btn-primary",
                        r#type: "button",
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                transfer_open.set(true);
                                if transfer_session.peek().is_none() {
                                    transfer_busy.set(true);
                                    let api = api.clone();
                                    spawn(async move {
                                        match api.create_transfer(&[]).await {
                                            Ok(sess) => {
                                                transfer_files.set(sess.files.clone());
                                                transfer_session.set(Some(sess));
                                            }
                                            Err(err) => toast.error(format!("Transfer failed: {err}")),
                                        }
                                        transfer_busy.set(false);
                                    });
                                }
                            }
                        },
                        Icon { kind: IconKind::Share, size: 16 }
                        span { "Wi-Fi Transfer" }
                    }
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        onclick: move |_| refresh_nonce.set(refresh_nonce().wrapping_add(1)),
                        Icon { kind: IconKind::Refresh, size: 16 }
                        span { "Refresh" }
                    }
                }
            }

            div { class: "mm-storage-card", style: "margin-bottom: 16px;",
                div { class: "mm-storage-top",
                    span { "Workspace Storage ({total_count} files)" }
                    span { class: "mm-storage-total", "{format_bytes(total_bytes)}" }
                }
                div { class: "mm-storage-breakdown",
                    div { class: "mm-break-item",
                        span { class: "mm-dot video" }
                        div {
                            strong { "Media ({media_rows.read().len()})" }
                            span { "{format_bytes(media_bytes)}" }
                        }
                    }
                    div { class: "mm-break-item",
                        span { class: "mm-dot audio" }
                        div {
                            strong { "Converted ({converted_rows.read().len()})" }
                            span { "{format_bytes(converted_bytes)}" }
                        }
                    }
                    div { class: "mm-break-item",
                        span { class: "mm-dot image" }
                        div {
                            strong { "Vault Notes ({vault_rows.read().len()})" }
                            span { "{folders.read().len()} local folders" }
                        }
                    }
                }
            }

            div { class: "media-controls",
                div { class: "filter-tabs", role: "tablist",
                    button {
                        class: if active_tab() == FileTab::All { "filter-tab active" } else { "filter-tab" },
                        onclick: move |_| active_tab.set(FileTab::All),
                        span { "All Files" }
                        span { class: "filter-count", "{total_count}" }
                    }
                    button {
                        class: if active_tab() == FileTab::Media { "filter-tab active" } else { "filter-tab" },
                        onclick: move |_| active_tab.set(FileTab::Media),
                        span { "Media" }
                        span { class: "filter-count", "{media_rows.read().len()}" }
                    }
                    button {
                        class: if active_tab() == FileTab::Converted { "filter-tab active" } else { "filter-tab" },
                        onclick: move |_| active_tab.set(FileTab::Converted),
                        span { "Converted" }
                        span { class: "filter-count", "{converted_rows.read().len()}" }
                    }
                    button {
                        class: if active_tab() == FileTab::Vault { "filter-tab active" } else { "filter-tab" },
                        onclick: move |_| active_tab.set(FileTab::Vault),
                        span { "Vault" }
                        span { class: "filter-count", "{vault_rows.read().len()}" }
                    }
                    button {
                        class: if active_tab() == FileTab::Folders { "filter-tab active" } else { "filter-tab" },
                        onclick: move |_| {
                            active_folder.set(None);
                            active_tab.set(FileTab::Folders);
                        },
                        span { "Device Folders" }
                        span { class: "filter-count", "{folders.read().len()}" }
                    }
                    button {
                        class: if active_tab() == FileTab::Large { "filter-tab active" } else { "filter-tab" },
                        onclick: move |_| active_tab.set(FileTab::Large),
                        span { "Large (≥50 MB)" }
                        span { class: "filter-count", "{large_count}" }
                    }
                }

                div { class: "search-group",
                    div { class: "search-input-wrap",
                        Icon { kind: IconKind::Search, size: 16, class: "search-icon".to_string() }
                        input {
                            class: "input search-input",
                            r#type: "search",
                            placeholder: "Search files or folders…",
                            value: "{query}",
                            oninput: move |e| query.set(e.value()),
                        }
                    }
                }
            }

            if loading() {
                div { class: "empty-panel", p { "Scanning workspace & local folders…" } }
            } else if active_tab() == FileTab::Folders {
                if let Some((_, ref fname)) = active_folder() {
                    div { style: "margin-bottom: 12px; display: flex; align-items: center; gap: 10px;",
                        button {
                            class: "btn-secondary sm",
                            onclick: move |_| active_folder.set(None),
                            Icon { kind: IconKind::ChevronLeft, size: 15 }
                            span { "Back to Folders" }
                        }
                        strong { "{fname}" }
                    }
                    if folder_items_loading() {
                        div { class: "empty-panel", p { "Loading files in folder…" } }
                    } else if folder_items.read().is_empty() {
                        div { class: "empty-panel", p { "No media files found in this folder." } }
                    } else {
                        div { class: "media-table-view",
                            table { class: "media-table",
                                thead {
                                    tr {
                                        th { "Name" }
                                        th { "Type" }
                                        th { "Size" }
                                        th { class: "align-right", "Actions" }
                                    }
                                }
                                tbody {
                                    for item in folder_items.read().iter().filter(|it| q_lower.is_empty() || it.name.to_lowercase().contains(&q_lower)).cloned() {
                                        {
                                            let sz = format_bytes(item.size);
                                            let item_id = item.id.clone();
                                            let nav_play = nav.clone();
                                            let dl_url = api.local_stream_url(&item.url);
                                            let item_name = item.name.clone();
                                            rsx! {
                                                tr { key: "{item.id}",
                                                    td { class: "table-file-cell",
                                                        Icon { kind: IconKind::File, size: 16 }
                                                        span { class: "file-name-text", "{item.name}" }
                                                    }
                                                    td { "{item.category}" }
                                                    td { "{sz}" }
                                                    td { class: "align-right",
                                                        div { class: "table-actions-row",
                                                            button {
                                                                class: "button primary sm",
                                                                onclick: move |_| {
                                                                    handoff.pending.write().open_local_item_id = Some(item_id.clone());
                                                                    nav_play.push(Route::Media {});
                                                                },
                                                                Icon { kind: IconKind::Play, size: 14 }
                                                                span { "Open" }
                                                            }
                                                            a {
                                                                class: "icon-button sm",
                                                                href: "{dl_url}",
                                                                download: "{item_name}",
                                                                title: "Save copy",
                                                                Icon { kind: IconKind::Download, size: 14 }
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
                } else if folders_filtered.is_empty() {
                    div { class: "empty-panel",
                        Icon { kind: IconKind::Folder, size: 32 }
                        p { "No local device folders indexed yet. Click \"+ Add Folder\" above to mount any drive or folder." }
                    }
                } else {
                    div { class: "lf-folder-grid",
                        for folder in folders_filtered {
                            {
                                let fid = folder.id.clone();
                                let fname = folder.name.clone();
                                let api_open = api.clone();
                                let sz = format_bytes(folder.total_size);
                                rsx! {
                                    button {
                                        key: "fm-{fid}",
                                        class: "lf-folder-row",
                                        r#type: "button",
                                        onclick: move |_| {
                                            let f_id = fid.clone();
                                            let f_name = fname.clone();
                                            active_folder.set(Some((f_id.clone(), f_name)));
                                            folder_items_loading.set(true);
                                            let api_c = api_open.clone();
                                            spawn(async move {
                                                if let Ok(res) = api_c.list_local_folder_items(&f_id).await {
                                                    folder_items.set(res.items);
                                                } else {
                                                    folder_items.set(Vec::new());
                                                }
                                                folder_items_loading.set(false);
                                            });
                                        },
                                        div { class: "lf-folder-icon",
                                            Icon { kind: IconKind::Folder, size: 28 }
                                        }
                                        div { class: "lf-folder-meta",
                                            span { class: "lf-folder-name", "{folder.name}" }
                                            div { class: "lf-folder-sub",
                                                span { "{folder.count} items" }
                                                span { class: "lf-size-pill", "{sz}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if filtered_rows.is_empty() {
                div { class: "empty-panel",
                    Icon { kind: IconKind::File, size: 32 }
                    p { "No files match this filter." }
                }
            } else {
                div { class: "media-table-view",
                    table { class: "media-table",
                        thead {
                            tr {
                                th { "Name" }
                                th { "Workspace" }
                                th { "Format" }
                                th { "Size" }
                                th { class: "align-right", "Actions" }
                            }
                        }
                        tbody {
                            for row in filtered_rows {
                                {
                                    let r_name = row.name.clone();
                                    let r_area = row.area;
                                    let r_vpath = row.vault_path.clone();
                                    let sz = format_bytes(row.size);
                                    let dl_url = if r_area == "Media" {
                                        api.media_url(&r_name)
                                    } else {
                                        api.convert_download_url(&r_name)
                                    };
                                    let nav_row = nav.clone();
                                    let api_del = api.clone();
                                    rsx! {
                                        tr { key: "{row.id}",
                                            td { class: "table-file-cell",
                                                Icon {
                                                    kind: if r_area == "Media" { IconKind::Media } else if r_area == "Vault" { IconKind::Vault } else { IconKind::File },
                                                    size: 16,
                                                }
                                                span { class: "file-name-text", "{row.name}" }
                                            }
                                            td { "{r_area}" }
                                            td { "{row.ext}" }
                                            td { "{sz}" }
                                            td { class: "align-right",
                                                div { class: "table-actions-row",
                                                    if r_area == "Vault" {
                                                        button {
                                                            class: "button secondary sm",
                                                            onclick: move |_| {
                                                                handoff.pending.write().vault_open_path = Some(r_vpath.clone());
                                                                nav_row.push(Route::Vault {});
                                                            },
                                                            "Open Note"
                                                        }
                                                    } else {
                                                        a {
                                                            class: "button secondary sm",
                                                            href: "{dl_url}",
                                                            download: "{r_name}",
                                                            Icon { kind: IconKind::Download, size: 14 }
                                                            span { "Save" }
                                                        }
                                                    }
                                                    if r_area != "Vault" {
                                                        button {
                                                            class: "icon-button sm danger",
                                                            title: "Delete file",
                                                            onclick: {
                                                                let del_name = row.name.clone();
                                                                let del_area = row.area;
                                                                move |_| {
                                                                    let api_c = api_del.clone();
                                                                    let dn = del_name.clone();
                                                                    spawn(async move {
                                                                        let res = if del_area == "Media" {
                                                                            api_c.delete_media(&dn).await
                                                                        } else {
                                                                            api_c.delete_converted(&dn).await
                                                                        };
                                                                        match res {
                                                                            Ok(_) => {
                                                                                toast.success(format!("Deleted {dn}"));
                                                                                refresh_nonce.set(refresh_nonce().wrapping_add(1));
                                                                            }
                                                                            Err(err) => toast.error(err),
                                                                        }
                                                                    });
                                                                }
                                                            },
                                                            Icon { kind: IconKind::Trash, size: 14 }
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

            if transfer_open() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| transfer_open.set(false),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "Direct Wi-Fi File Transfer" }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| transfer_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            if let Some(sess) = transfer_session.read().clone() {
                                div { class: "transfer-card",
                                    div { class: "transfer-pin-box",
                                        span { class: "muted", "6-Digit Transfer PIN" }
                                        strong { class: "transfer-pin", "{sess.pin}" }
                                    }
                                    if !sess.qr_svg.is_empty() {
                                        div { class: "transfer-qr", dangerous_inner_html: "{sess.qr_svg}" }
                                    }
                                    code { class: "diag-code", "{sess.join_url}" }
                                }
                                div { class: "transfer-file-list",
                                    for f in transfer_files.read().iter() {
                                        {
                                            let dl = api.transfer_download_url(&sess.session_id, &f.id, &sess.session_token);
                                            let sz = format_bytes(f.size);
                                            rsx! {
                                                div { key: "ft-{f.id}", class: "transfer-file-row",
                                                    span { "{f.name} ({sz})" }
                                                    a { class: "button secondary sm", href: "{dl}", download: "{f.name}", "Save" }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if transfer_busy() {
                                p { "Starting transfer session…" }
                            } else {
                                p { "Unable to start transfer session." }
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "button secondary",
                                onclick: {
                                    let api = api.clone();
                                    move |_| {
                                        if let Some(sess) = transfer_session.peek().clone() {
                                            let api_c = api.clone();
                                            spawn(async move {
                                                let _ = api_c.stop_transfer(&sess.session_id).await;
                                            });
                                        }
                                        transfer_session.set(None);
                                        transfer_files.set(Vec::new());
                                        transfer_open.set(false);
                                    }
                                },
                                "Stop Transfer"
                            }
                        }
                    }
                }
            }
        }
    }
}
