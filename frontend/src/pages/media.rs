use dioxus::prelude::*;

use crate::api::{use_api_client, MediaFile, MediaListResponse};
use crate::app::Route;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[derive(Clone, PartialEq, Debug)]
pub struct ActivePlayItem {
    pub name: String,
    pub url: String,
    pub is_local: bool,
    pub size: Option<u64>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LocalMediaItem {
    pub name: String,
    pub size: u64,
    pub url: String,
    pub category: MediaCategory,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MediaCategory {
    All,
    Video,
    Audio,
    Image,
}

#[derive(Clone, Copy, PartialEq)]
enum SortBy {
    Name,
    SizeDesc,
    Type,
}

#[derive(Clone, PartialEq, Debug)]
struct DisplayItem {
    name: String,
    size: u64,
    category: MediaCategory,
    url: String,
    is_local: bool,
    meta: String,
    duration: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    codec: Option<String>,
}

#[component]
pub fn Media() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut media_list = use_signal(|| MediaListResponse {
        video: vec![],
        audio: vec![],
        image: vec![],
    });
    let mut local_library = use_signal(Vec::<LocalMediaItem>::new);
    let mut filter = use_signal(|| MediaCategory::All);
    let mut sort_by = use_signal(|| SortBy::Name);
    let mut search = use_signal(String::new);
    let mut view_mode = use_signal(|| "grid".to_string());
    let mut active_player_item = use_signal(|| None::<ActivePlayItem>);
    let mut loading = use_signal(|| true);
    let mut uploading_server = use_signal(|| false);
    let mut upload_cancelled = use_signal(|| false);
    let mut active_upload_name = use_signal(|| None::<String>);
    let mut server_sync_info_open = use_signal(|| false);
    let mut remote_browser_open = use_signal(|| false);
    let mut remote_path = use_signal(|| "/".to_string());
    let mut remote_files = use_signal(Vec::<crate::api::types::RemoteFile>::new);
    let mut remote_loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    // Modals
    let mut rename_target = use_signal(|| None::<(String, bool)>); // (name, is_local)
    let mut rename_input = use_signal(String::new);
    let mut delete_target = use_signal(|| None::<(String, bool)>); // (name, is_local)

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            match api.list_media().await {
                Ok(list) => {
                    media_list.set(list);
                    error.set(None);
                }
                Err(e) => error.set(Some(e)),
            }
            loading.set(false);
        });
    });

    // Merge server media and zero-upload local media
    let server_snapshot = media_list.read().clone();
    let local_snapshot = local_library.read().clone();

    let mut all_entries: Vec<DisplayItem> = Vec::new();

    // 1. Local zero-upload items
    for item in &local_snapshot {
        all_entries.push(DisplayItem {
            name: item.name.clone(),
            size: item.size,
            category: item.category,
            url: item.url.clone(),
            is_local: true,
            meta: "Direct Local File".to_string(),
            duration: None,
            width: None,
            height: None,
            codec: None,
        });
    }

    // 2. Server uploaded items
    for f in &server_snapshot.video {
        all_entries.push(DisplayItem {
            name: f.name.clone(),
            size: f.size,
            category: MediaCategory::Video,
            url: api.media_url(&f.name),
            is_local: false,
            meta: format_meta(f),
            duration: f.duration,
            width: f.width,
            height: f.height,
            codec: f.codec.clone(),
        });
    }
    for f in &server_snapshot.audio {
        all_entries.push(DisplayItem {
            name: f.name.clone(),
            size: f.size,
            category: MediaCategory::Audio,
            url: api.media_url(&f.name),
            is_local: false,
            meta: format_meta(f),
            duration: f.duration,
            width: None,
            height: None,
            codec: None,
        });
    }
    for f in &server_snapshot.image {
        all_entries.push(DisplayItem {
            name: f.name.clone(),
            size: f.size,
            category: MediaCategory::Image,
            url: api.media_url(&f.name),
            is_local: false,
            meta: format_meta(f),
            duration: None,
            width: f.width,
            height: f.height,
            codec: None,
        });
    }

    // Filter by active category
    let active_filter = *filter.read();
    if active_filter != MediaCategory::All {
        all_entries.retain(|e| e.category == active_filter);
    }

    // Filter by search query
    let query = search.read().trim().to_lowercase();
    if !query.is_empty() {
        all_entries.retain(|e| e.name.to_lowercase().contains(&query));
    }

    // Sort entries
    match *sort_by.read() {
        SortBy::Name => all_entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        SortBy::SizeDesc => all_entries.sort_by(|a, b| b.size.cmp(&a.size)),
        SortBy::Type => all_entries.sort_by_key(|e| category_rank(e.category)),
    }

    let ordered_names: Vec<String> = all_entries.iter().map(|e| e.name.clone()).collect();
    let total_count = all_entries.len();

    rsx! {
        section { class: "media-workspace",
            div { class: "workspace-hero media-hero",
                div { class: "workspace-icon",
                    Icon { kind: IconKind::Media, size: 30 }
                }
                div { class: "workspace-hero-text",
                    h1 { "Media Studio" }
                    p { "Zero-upload 4K/IMAX cinema playback, 200% audio equalizer, multi-track subtitles, and remote NAS streaming." }
                }
                div { class: "workspace-hero-actions",
                    // Action 1: Instant Single Play
                    label { class: "btn-primary", r#for: "local-video-player-input",
                        Icon { kind: IconKind::Media, size: 18 }
                        span { "Play Movie / Video" }
                    }
                    input {
                        class: "sr-only",
                        id: "local-video-player-input",
                        r#type: "file",
                        accept: "video/*,audio/*,image/*",
                        onchange: move |_| {
                            spawn(async move {
                                let mut eval = document::eval(r#"
                                    let el = document.getElementById("local-video-player-input");
                                    if (el && el.files && el.files[0]) {
                                        let file = el.files[0];
                                        let blobUrl = URL.createObjectURL(file);
                                        dioxus.send(file.name + "\n" + blobUrl + "\n" + file.size);
                                    }
                                "#);
                                if let Ok(msg) = eval.recv::<String>().await {
                                    let mut parts = msg.splitn(3, '\n');
                                    let name = parts.next().unwrap_or("Local Media").to_string();
                                    let url = parts.next().unwrap_or("").to_string();
                                    let size = parts.next().and_then(|s| s.parse::<u64>().ok());
                                    if !url.is_empty() {
                                        active_player_item.set(Some(ActivePlayItem {
                                            name,
                                            url,
                                            is_local: true,
                                            size,
                                        }));
                                    }
                                }
                            });
                        },
                    }

                    // Action 2: Add multiple media files to Local Library (Instant Zero Upload)
                    label { class: "btn-secondary", r#for: "import-media-library-input",
                        Icon { kind: IconKind::Plus, size: 16 }
                        span { "Add to Local Library (0 Upload)" }
                    }
                    input {
                        class: "sr-only",
                        id: "import-media-library-input",
                        r#type: "file",
                        multiple: true,
                        accept: "video/*,audio/*,image/*",
                        onchange: move |_| {
                            spawn(async move {
                                let mut eval = document::eval(r#"
                                    let el = document.getElementById("import-media-library-input");
                                    if (el && el.files && el.files.length > 0) {
                                        let lines = [];
                                        for (let i = 0; i < el.files.length; i++) {
                                            let f = el.files[i];
                                            let url = URL.createObjectURL(f);
                                            let cat = "video";
                                            if (f.type.startsWith("audio/")) cat = "audio";
                                            else if (f.type.startsWith("image/")) cat = "image";
                                            else {
                                                let ext = f.name.split('.').pop().toLowerCase();
                                                if (["mp3", "wav", "flac", "ogg", "m4a", "aac"].includes(ext)) cat = "audio";
                                                else if (["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg"].includes(ext)) cat = "image";
                                            }
                                            lines.push(f.name + "\t" + f.size + "\t" + cat + "\t" + url);
                                        }
                                        dioxus.send(lines.join("\n"));
                                    }
                                "#);
                                if let Ok(msg) = eval.recv::<String>().await {
                                    let mut new_items = Vec::new();
                                    for line in msg.lines() {
                                        let parts: Vec<&str> = line.split('\t').collect();
                                        if parts.len() == 4 {
                                            let name = parts[0].to_string();
                                            let size = parts[1].parse::<u64>().unwrap_or(0);
                                            let cat = match parts[2] {
                                                "audio" => MediaCategory::Audio,
                                                "image" => MediaCategory::Image,
                                                _ => MediaCategory::Video,
                                            };
                                            let url = parts[3].to_string();
                                            new_items.push(LocalMediaItem { name, size, url, category: cat });
                                        }
                                    }
                                    let count = new_items.len();
                                    if count > 0 {
                                        local_library.write().extend(new_items);
                                        toast.success(format!("Added {count} media file{} to Library (0 upload)", if count == 1 { "" } else { "s" }));
                                    }
                                }
                            });
                        },
                    }

                    // Optional Action 3: Upload files to server storage with Cancel Support
                    label {
                        class: if uploading_server() { "btn-secondary disabled" } else { "btn-secondary" },
                        r#for: "server-upload-input",
                        title: "Upload files to server storage folder for LAN sharing",
                        Icon { kind: IconKind::Upload, size: 16 }
                        span { if uploading_server() { "Uploading…" } else { "Server Sync" } }
                    }
                    button {
                        class: "icon-button sm",
                        title: "What is Server Sync? Click for details",
                        onclick: move |_| server_sync_info_open.set(true),
                        Icon { kind: IconKind::Alert, size: 15 }
                    }
                    // Optional Action 4: Browse & Import from Home Server / NAS (CasaOS, TrueNAS, WebDAV)
                    button {
                        class: "btn-secondary",
                        title: "Browse and stream/import media from your CasaOS or NAS server",
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                remote_browser_open.set(true);
                                remote_loading.set(true);
                                let api = api.clone();
                                let path = remote_path().clone();
                                spawn(async move {
                                    if let Ok(res) = api.browse_cloud("casaos_nas", &path).await {
                                        remote_files.set(res.files);
                                    }
                                    remote_loading.set(false);
                                });
                            }
                        },
                        Icon { kind: IconKind::Server, size: 16 }
                        span { "NAS / CasaOS" }
                    }
                    input {
                        class: "sr-only",
                        id: "server-upload-input",
                        r#type: "file",
                        multiple: true,
                        accept: "video/*,audio/*,image/*",
                        disabled: uploading_server(),
                        onchange: {
                            let api = api.clone();
                            move |event| {
                                let files = event.files();
                                if files.is_empty() { return; }
                                let first_name = files.first().map(|f| f.name());
                                active_upload_name.set(first_name);
                                upload_cancelled.set(false);
                                uploading_server.set(true);
                                let api = api.clone();
                                spawn(async move {
                                    let mut payload = Vec::with_capacity(files.len());
                                    for f in files {
                                        if *upload_cancelled.read() {
                                            uploading_server.set(false);
                                            active_upload_name.set(None);
                                            return;
                                        }
                                        active_upload_name.set(Some(f.name()));
                                        if let Ok(bytes) = f.read_bytes().await {
                                            if *upload_cancelled.read() {
                                                uploading_server.set(false);
                                                active_upload_name.set(None);
                                                return;
                                            }
                                            payload.push((f.name(), bytes.to_vec()));
                                        }
                                    }
                                    if *upload_cancelled.read() {
                                        uploading_server.set(false);
                                        active_upload_name.set(None);
                                        return;
                                    }
                                    if payload.is_empty() {
                                        uploading_server.set(false);
                                        active_upload_name.set(None);
                                        toast.error("Could not read files");
                                        return;
                                    }
                                    let count = payload.len();
                                    match api.upload_media_files(payload).await {
                                        Ok(_) => {
                                            if !*upload_cancelled.read() {
                                                toast.success(format!("Saved {count} file{} to server disk", if count == 1 { "" } else { "s" }));
                                                if let Ok(list) = api.list_media().await {
                                                    media_list.set(list);
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            if !*upload_cancelled.read() {
                                                toast.error(format!("Server upload error: {err}"));
                                            }
                                        }
                                    }
                                    uploading_server.set(false);
                                    active_upload_name.set(None);
                                });
                            }
                        },
                    }
                }
            }

            // Server Sync In-Progress Banner with Cancel Upload Button
            if uploading_server() {
                div { class: "server-sync-upload-banner",
                    div { class: "sync-banner-info",
                        Icon { kind: IconKind::Upload, size: 24 }
                        div { class: "sync-banner-text",
                            strong { "Server Sync in Progress…" }
                            p {
                                if let Some(n) = active_upload_name.read().as_ref() {
                                    "Transferring \"{n}\" to backend server storage (uploads/) for shared LAN streaming..."
                                } else {
                                    "Transferring file(s) to backend server storage (uploads/)..."
                                }
                            }
                        }
                    }
                    div { class: "sync-banner-actions",
                        button {
                            class: "button danger sm",
                            title: "Stop and cancel this upload",
                            onclick: move |_| {
                                upload_cancelled.set(true);
                                uploading_server.set(false);
                                active_upload_name.set(None);
                                toast.info("Server upload cancelled");
                            },
                            Icon { kind: IconKind::Close, size: 14 }
                            span { "Cancel Upload" }
                        }
                    }
                }
            }

            // Zero-Upload VLC/MX Theatre Dropzone
            div { class: "media-theatre-dropzone",
                label {
                    r#for: "local-video-player-input",
                    class: "theatre-dropzone-label",
                    div { class: "theatre-dropzone-content",
                        div { class: "theatre-icon-circle",
                            Icon { kind: IconKind::Media, size: 36 }
                        }
                        div { class: "theatre-dropzone-text",
                            strong { "Open Any Movie or Audio to Play Instantly" }
                            p { "Direct local hardware-accelerated streaming (like VLC & MX Player). Zero upload, zero latency, zero disk copying." }
                            div { class: "theatre-formats-row",
                                span { "4K MP4" }
                                span { "MKV" }
                                span { "WebM" }
                                span { "MOV" }
                                span { "AVI" }
                                span { "MP3" }
                                span { "FLAC" }
                                span { "WAV" }
                            }
                        }
                    }
                }
            }

            // Workspace Library Header & Controls
            div { class: "media-controls",
                div { class: "filter-tabs", role: "tablist",
                    FilterTab {
                        label: "All Files",
                        count: total_count,
                        active: matches!(active_filter, MediaCategory::All),
                        onclick: move |_| filter.set(MediaCategory::All),
                    }
                    FilterTab {
                        label: "Videos",
                        count: all_entries.iter().filter(|e| e.category == MediaCategory::Video).count(),
                        active: matches!(active_filter, MediaCategory::Video),
                        onclick: move |_| filter.set(MediaCategory::Video),
                    }
                    FilterTab {
                        label: "Audio",
                        count: all_entries.iter().filter(|e| e.category == MediaCategory::Audio).count(),
                        active: matches!(active_filter, MediaCategory::Audio),
                        onclick: move |_| filter.set(MediaCategory::Audio),
                    }
                    FilterTab {
                        label: "Images",
                        count: all_entries.iter().filter(|e| e.category == MediaCategory::Image).count(),
                        active: matches!(active_filter, MediaCategory::Image),
                        onclick: move |_| filter.set(MediaCategory::Image),
                    }
                }

                div { class: "search-group",
                    input {
                        class: "input",
                        r#type: "search",
                        placeholder: "Search library…",
                        value: "{search}",
                        oninput: move |e| search.set(e.value()),
                    }
                }

                div { class: "control-group",
                    select {
                        class: "input",
                        value: match *sort_by.read() {
                            SortBy::Name => "name",
                            SortBy::SizeDesc => "size",
                            SortBy::Type => "type",
                        },
                        onchange: move |e| {
                            match e.value().as_str() {
                                "size" => sort_by.set(SortBy::SizeDesc),
                                "type" => sort_by.set(SortBy::Type),
                                _ => sort_by.set(SortBy::Name),
                            }
                        },
                        option { value: "name", "Sort: Name (A-Z)" }
                        option { value: "size", "Sort: Size (Largest)" }
                        option { value: "type", "Sort: Type" }
                    }

                    div { class: "segmented-control",
                        button {
                            class: if view_mode() == "grid" { "selected" } else { "" },
                            onclick: move |_| view_mode.set("grid".to_string()),
                            title: "Grid view",
                            Icon { kind: IconKind::Grid, size: 16 }
                        }
                        button {
                            class: if view_mode() == "list" { "selected" } else { "" },
                            onclick: move |_| view_mode.set("list".to_string()),
                            title: "List view",
                            Icon { kind: IconKind::List, size: 16 }
                        }
                    }
                }
            }

            if let Some(err) = error.read().as_ref() {
                div { class: "alert-banner error",
                    Icon { kind: IconKind::Alert, size: 18 }
                    p { "{err}" }
                }
            }

            if loading() {
                div { class: "empty-panel",
                    p { "Scanning media library…" }
                }
            } else if all_entries.is_empty() {
                div { class: "empty-panel",
                    div { class: "empty-panel-icon",
                        Icon { kind: IconKind::Media, size: 40 }
                    }
                    h3 { "Library is Empty" }
                    p { "Click \"Play Movie / Video\" above to play any local movie directly without uploading, or click \"Add to Local Library\" to organize your playlist." }
                }
            } else if view_mode() == "grid" {
                div { class: "media-grid",
                    for entry in all_entries.clone() {
                        {
                            let name = entry.name.clone();
                            let name_play = name.clone();
                            let name_rename = name.clone();
                            let name_delete = name.clone();
                            let media_src = entry.url.clone();
                            let is_local = entry.is_local;
                            let size_label = format_file_size(entry.size);
                            let meta_info = entry.meta.clone();
                            let w_opt = entry.width;
                            let h_opt = entry.height;
                            let dur_opt = entry.duration;
                            let codec_opt = entry.codec.clone();

                            rsx! {
                                div { key: "{name}_{is_local}", class: "media-card",
                                    div {
                                        class: "media-thumbnail",
                                        onclick: {
                                            let name_play = name_play.clone();
                                            let media_src = media_src.clone();
                                            move |_| {
                                                active_player_item.set(Some(ActivePlayItem {
                                                    name: name_play.clone(),
                                                    url: media_src.clone(),
                                                    is_local,
                                                    size: Some(entry.size),
                                                }));
                                            }
                                        },
                                        match entry.category {
                                            MediaCategory::Image => rsx! {
                                                img {
                                                    src: "{media_src}",
                                                    alt: "{name}",
                                                    loading: "lazy",
                                                }
                                                span { class: "badge-image", "IMG" }
                                            },
                                            MediaCategory::Video => rsx! {
                                                div { class: "thumb-icon",
                                                    Icon { kind: IconKind::Media, size: 36 }
                                                }
                                                span { class: "badge-video", "VIDEO" }
                                            },
                                            MediaCategory::Audio => rsx! {
                                                div { class: "thumb-icon",
                                                    Icon { kind: IconKind::Music, size: 36 }
                                                }
                                                span { class: "badge-audio", "AUDIO" }
                                            },
                                            _ => rsx! {
                                                div { class: "thumb-icon",
                                                    Icon { kind: IconKind::File, size: 36 }
                                                }
                                            },
                                        }
                                    }
                                    div { class: "media-info",
                                        div { class: "media-title", title: "{name}", "{name}" }
                                        div { class: "media-meta",
                                            if is_local {
                                                span { class: "local-file-tag", "⚡ Local (0 Upload)" }
                                            } else {
                                                span { class: "server-file-tag", "☁️ Server" }
                                            }
                                            span { "{size_label}" }
                                        }
                                        if w_opt.is_some() || dur_opt.is_some() || codec_opt.is_some() {
                                            div { class: "meta-badges-row",
                                                if let (Some(w), Some(h)) = (w_opt, h_opt) {
                                                    span { class: "meta-badge-res",
                                                        if h >= 2160 { "4K UHD" }
                                                        else if h >= 1440 { "2K QHD" }
                                                        else if h >= 1080 { "1080p FHD" }
                                                        else if h >= 720 { "720p HD" }
                                                        else { "{w}×{h}" }
                                                    }
                                                }
                                                if let Some(dur) = dur_opt {
                                                    span { class: "meta-badge-dur", "⏱️ {format_duration(dur)}" }
                                                }
                                                if let Some(c) = codec_opt.as_ref() {
                                                    span { class: "meta-badge-codec", "{c}" }
                                                }
                                            }
                                        } else if !meta_info.is_empty() {
                                            div { class: "media-meta",
                                                span { "{meta_info}" }
                                            }
                                        }
                                        div { class: "media-actions",
                                            button {
                                                class: "btn-primary sm",
                                                onclick: {
                                                    let name_play = name_play.clone();
                                                    let media_src = media_src.clone();
                                                    move |_| {
                                                        active_player_item.set(Some(ActivePlayItem {
                                                            name: name_play.clone(),
                                                            url: media_src.clone(),
                                                            is_local,
                                                            size: Some(entry.size),
                                                        }));
                                                    }
                                                },
                                                Icon { kind: IconKind::Media, size: 14 }
                                                span { "Play" }
                                            }
                                            button {
                                                class: "icon-button sm",
                                                title: "Rename item",
                                                onclick: move |_| {
                                                    rename_input.set(name_rename.clone());
                                                    rename_target.set(Some((name_rename.clone(), is_local)));
                                                },
                                                Icon { kind: IconKind::Edit, size: 14 }
                                            }
                                            button {
                                                class: "icon-button sm danger",
                                                title: "Remove from library",
                                                onclick: move |_| delete_target.set(Some((name_delete.clone(), is_local))),
                                                Icon { kind: IconKind::Trash, size: 14 }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                div { class: "media-table-view",
                    table { class: "media-table",
                        thead {
                            tr {
                                th { "File Name" }
                                th { "Source" }
                                th { "Type" }
                                th { "Size" }
                                th { class: "align-right", "Actions" }
                            }
                        }
                        tbody {
                            for entry in all_entries.clone() {
                                {
                                    let name = entry.name.clone();
                                    let name_play = name.clone();
                                    let name_rename = name.clone();
                                    let name_delete = name.clone();
                                    let media_src = entry.url.clone();
                                    let is_local = entry.is_local;
                                    let size_label = format_file_size(entry.size);
                                    let cat_label = category_name(entry.category);

                                    rsx! {
                                        tr { key: "{name}_{is_local}",
                                            td { class: "table-file-cell",
                                                Icon { kind: match entry.category {
                                                    MediaCategory::Video => IconKind::Media,
                                                    MediaCategory::Audio => IconKind::Music,
                                                    MediaCategory::Image => IconKind::Image,
                                                    _ => IconKind::File,
                                                }, size: 16 }
                                                span { class: "file-name-text", "{name}" }
                                            }
                                            td {
                                                if is_local {
                                                    span { class: "local-file-tag", "⚡ Local (0 Upload)" }
                                                } else {
                                                    span { class: "server-file-tag", "☁️ Server" }
                                                }
                                            }
                                            td { "{cat_label}" }
                                            td { "{size_label}" }
                                            td { class: "align-right",
                                                div { class: "table-actions-row",
                                                    button {
                                                        class: "button primary sm",
                                                        onclick: {
                                                            let name_play = name_play.clone();
                                                            let media_src = media_src.clone();
                                                            move |_| {
                                                                active_player_item.set(Some(ActivePlayItem {
                                                                    name: name_play.clone(),
                                                                    url: media_src.clone(),
                                                                    is_local,
                                                                    size: Some(entry.size),
                                                                }));
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Media, size: 14 }
                                                        span { "Play" }
                                                    }
                                                    button {
                                                        class: "icon-button sm",
                                                        title: "Rename",
                                                        onclick: move |_| {
                                                            rename_input.set(name_rename.clone());
                                                            rename_target.set(Some((name_rename.clone(), is_local)));
                                                        },
                                                        Icon { kind: IconKind::Edit, size: 14 }
                                                    }
                                                    button {
                                                        class: "icon-button sm danger",
                                                        title: "Remove",
                                                        onclick: move |_| delete_target.set(Some((name_delete.clone(), is_local))),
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

            // Built-in VLC / MX Theatre Player Modal
            if let Some(item) = active_player_item.read().clone() {
                MediaPlayerModal {
                    item: item,
                    playlist: ordered_names.clone(),
                    on_select: {
                        let api = api.clone();
                        let all_entries = all_entries.clone();
                        move |next_name: String| {
                            if let Some(target) = all_entries.iter().find(|e| e.name == next_name) {
                                active_player_item.set(Some(ActivePlayItem {
                                    url: target.url.clone(),
                                    name: target.name.clone(),
                                    is_local: target.is_local,
                                    size: Some(target.size),
                                }));
                            } else {
                                active_player_item.set(Some(ActivePlayItem {
                                    url: api.media_url(&next_name),
                                    name: next_name,
                                    is_local: false,
                                    size: None,
                                }));
                            }
                        }
                    },
                    on_close: move |_| active_player_item.set(None),
                }
            }

            // Rename Modal
            if let Some((old_name, is_local)) = rename_target.read().clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| rename_target.set(None),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "Rename Media Item" }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| rename_target.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            label { class: "label", "Enter New Filename" }
                            input {
                                class: "input",
                                value: "{rename_input}",
                                oninput: move |e| rename_input.set(e.value()),
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "button secondary",
                                onclick: move |_| rename_target.set(None),
                                "Cancel"
                            }
                            button {
                                class: "button primary",
                                onclick: {
                                    let old_n = old_name.clone();
                                    let api = api.clone();
                                    move |_| {
                                        let new_n = rename_input.read().trim().to_string();
                                        if new_n.is_empty() {
                                            toast.error("Filename cannot be empty");
                                            return;
                                        }
                                        if is_local {
                                            // Update local library
                                            let mut list = local_library.write();
                                            if let Some(item) = list.iter_mut().find(|it| it.name == old_n) {
                                                item.name = new_n.clone();
                                            }
                                            toast.success(format!("Renamed local item to {new_n}"));
                                            rename_target.set(None);
                                        } else {
                                            let api = api.clone();
                                            let old_target = old_n.clone();
                                            spawn(async move {
                                                match api.rename_media(&old_target, &new_n).await {
                                                    Ok(_) => {
                                                        toast.success(format!("Renamed to {new_n}"));
                                                        rename_target.set(None);
                                                        if let Ok(list) = api.list_media().await {
                                                            media_list.set(list);
                                                        }
                                                    }
                                                    Err(err) => toast.error(err),
                                                }
                                            });
                                        }
                                    }
                                },
                                "Rename"
                            }
                        }
                    }
                }
            }

            // Delete Modal
            if let Some((target_name, is_local)) = delete_target.read().clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| delete_target.set(None),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "Remove from Library" }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| delete_target.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            p {
                                "Are you sure you want to remove "
                                strong { "{target_name}" }
                                "?"
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "button secondary",
                                onclick: move |_| delete_target.set(None),
                                "Cancel"
                            }
                            button {
                                class: "button danger",
                                onclick: {
                                    let target_n = target_name.clone();
                                    let api = api.clone();
                                    move |_| {
                                        if is_local {
                                            local_library.write().retain(|it| it.name != target_n);
                                            toast.success(format!("Removed {target_n} from library"));
                                            delete_target.set(None);
                                        } else {
                                            let api = api.clone();
                                            let t = target_n.clone();
                                            spawn(async move {
                                                match api.delete_media(&t).await {
                                                    Ok(_) => {
                                                        toast.success(format!("Deleted {t}"));
                                                        delete_target.set(None);
                                                        if let Ok(list) = api.list_media().await {
                                                            media_list.set(list);
                                                        }
                                                    }
                                                    Err(err) => toast.error(err),
                                                }
                                            });
                                        }
                                    }
                                },
                                "Remove"
                            }
                        }
                    }
                }
            }

            // Server Sync Educational Modal
            if server_sync_info_open() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| server_sync_info_open.set(false),
                    div {
                        class: "modal-dialog",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            h3 { "What is Server Sync vs. Direct Local Play?" }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| server_sync_info_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            div { class: "tutorial-feature-list",
                                div { class: "tutorial-feature-item",
                                    span { class: "feature-bullet", "⚡" }
                                    div {
                                        strong { "Direct Local Play (Recommended • 0 Upload): " }
                                        p { "Streams video directly from your computer's local hard drive or SSD with 0 network transfer, 0 wait time, and 0 memory bloat. Ideal for 4K movies (2GB–50GB+), high-bitrate anime, and instant playback." }
                                    }
                                }
                                div { class: "tutorial-feature-item",
                                    span { class: "feature-bullet", "☁️" }
                                    div {
                                        strong { "Server Sync (Shared Network Storage): " }
                                        p { "Uploads and stores a copy of your file in FastMojoApp's backend \"uploads/\" directory. Use this when you want to stream this file to other devices on your home Wi-Fi (phones, tablets, Smart TVs) or run server-side ffprobe media analysis." }
                                    }
                                }
                                div { class: "tutorial-feature-item",
                                    span { class: "feature-bullet", "🛑" }
                                    div {
                                        strong { "Cancel Anytime: " }
                                        p { "If you start an upload by mistake or it's taking too long, click the \"Cancel Upload\" button on the banner to stop the upload immediately." }
                                    }
                                }
                            }
                        }
                        div { class: "modal-footer",
                            Link {
                                class: "button secondary",
                                to: Route::Tutorial {},
                                onclick: move |_| server_sync_info_open.set(false),
                                Icon { kind: IconKind::File, size: 14 }
                                span { "Open Full Tutorial & Shortcuts" }
                            }
                            button {
                                class: "button primary",
                                onclick: move |_| server_sync_info_open.set(false),
                                "Got It"
                            }
                        }
                    }
                }
            }

            // Remote NAS & CasaOS Media Browser Modal
            if remote_browser_open() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| remote_browser_open.set(false),
                    div {
                        class: "modal-dialog remote-browser-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "modal-header",
                            div { style: "display: flex; align-items: center; gap: 8px;",
                                Icon { kind: IconKind::Server, size: 20 }
                                h3 { "CasaOS / Home NAS Media Browser" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| remote_browser_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 12px;",
                                div { style: "display: flex; align-items: center; gap: 6px;",
                                    span { style: "font-weight: 600; font-size: 0.85rem; color: var(--text-muted);", "Directory:" }
                                    code { class: "diag-code", "{remote_path}" }
                                }
                                button {
                                    class: "button secondary sm",
                                    disabled: remote_loading(),
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            remote_loading.set(true);
                                            let api = api.clone();
                                            let path = remote_path().clone();
                                            spawn(async move {
                                                if let Ok(res) = api.browse_cloud("casaos_nas", &path).await {
                                                    remote_files.set(res.files);
                                                }
                                                remote_loading.set(false);
                                            });
                                        }
                                    },
                                    Icon { kind: IconKind::Refresh, size: 13 }
                                    span { "Refresh" }
                                }
                            }

                            if remote_loading() {
                                p { class: "status-text", "Fetching remote directory from WebDAV/NAS…" }
                            } else if remote_files.read().is_empty() {
                                p { class: "status-text", "No files found in this directory." }
                            } else {
                                div { class: "remote-file-list",
                                    for item in remote_files.read().iter() {
                                        {
                                            let item_path = item.path.clone();
                                            let item_name = item.name.clone();
                                            let is_dir = item.is_dir;
                                            let size_str = format_file_size(item.size);
                                            let mod_str = item.modified.clone().unwrap_or_default();

                                            rsx! {
                                                div {
                                                    key: "{item.path}",
                                                    class: "remote-file-row",
                                                    onclick: {
                                                        let api = api.clone();
                                                        let p = item_path.clone();
                                                        let n = item_name.clone();
                                                        move |_| {
                                                            if is_dir {
                                                                let p_target = p.clone();
                                                                remote_path.set(p_target.clone());
                                                                remote_loading.set(true);
                                                                let api = api.clone();
                                                                spawn(async move {
                                                                    if let Ok(res) = api.browse_cloud("casaos_nas", &p_target).await {
                                                                        remote_files.set(res.files);
                                                                    }
                                                                    remote_loading.set(false);
                                                                });
                                                            } else {
                                                                // Import and add to library
                                                                let api = api.clone();
                                                                let p_import = p.clone();
                                                                let t = n.clone();
                                                                spawn(async move {
                                                                    toast.info(format!("Importing {t} from NAS…"));
                                                                    match api.import_cloud("casaos_nas", &p_import).await {
                                                                        Ok(_) => {
                                                                            toast.success(format!("Imported {t} to library!"));
                                                                            if let Ok(list) = api.list_media().await {
                                                                                media_list.set(list);
                                                                            }
                                                                            remote_browser_open.set(false);
                                                                        }
                                                                        Err(e) => toast.error(e),
                                                                    }
                                                                });
                                                            }
                                                        }
                                                    },
                                                    div { class: "remote-file-left",
                                                        if is_dir {
                                                            Icon { kind: IconKind::Folder, size: 16 }
                                                        } else if item.file_type == "audio" {
                                                            Icon { kind: IconKind::Music, size: 16 }
                                                        } else {
                                                            Icon { kind: IconKind::Media, size: 16 }
                                                        }
                                                        span { class: "remote-file-name", "{item_name}" }
                                                    }
                                                    div { class: "remote-file-right",
                                                        if !is_dir {
                                                            span { "{size_str}" }
                                                        }
                                                        if !mod_str.is_empty() {
                                                            span { "{mod_str}" }
                                                        }
                                                        if is_dir {
                                                            Icon { kind: IconKind::ChevronRight, size: 14 }
                                                        } else {
                                                            span { class: "badge badge-success", "Import" }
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
        }
    }
}

#[component]
fn FilterTab(label: &'static str, count: usize, active: bool, onclick: EventHandler<MouseEvent>) -> Element {
    rsx! {
        button {
            class: if active { "filter-tab active" } else { "filter-tab" },
            role: "tab",
            aria_selected: active,
            onclick: onclick,
            span { "{label}" }
            span { class: "filter-count", "{count}" }
        }
    }
}

#[component]
fn MediaPlayerModal(
    item: ActivePlayItem,
    playlist: Vec<String>,
    on_select: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let filename = item.name.clone();
    let url = item.url.clone();
    let is_local = item.is_local;
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    let is_video =
        ["mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v"].contains(&ext.as_str());
    let is_audio = ["mp3", "wav", "flac", "ogg", "m4a", "aac", "wma"].contains(&ext.as_str());
    let is_image =
        ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff"].contains(&ext.as_str());

    // MX Player & VLC Advanced State
    let mut screen_locked = use_signal(|| false);
    let mut is_expanded = use_signal(|| false);
    let mut hw_mode = use_signal(|| "HW"); // HW, HW+, SW
    let mut volume = use_signal(|| 100.0_f64); // 0.0 to 200.0%
    let mut playback_rate = use_signal(|| 1.0_f64);
    let mut aspect_ratio = use_signal(|| "contain".to_string());
    let mut rotation = use_signal(|| 0_i32);
    let mut mirror_mode = use_signal(|| false);
    let mut night_mode = use_signal(|| false);
    let mut loop_mode = use_signal(|| false);
    let mut is_muted = use_signal(|| false);
    let size_badge_text = item.size.map(format_file_size).unwrap_or_else(|| "Local File".to_string());
    let ext_badge_text = ext.to_uppercase();

    // Audio Sync & Equalizer
    let mut audio_delay = use_signal(|| 0.0_f64); // -2.0 to +2.0 seconds
    let mut eq_preset = use_signal(|| "flat");
    let eq_band_bass = use_signal(|| 0.0_f64);
    let eq_band_low_mid = use_signal(|| 0.0_f64);
    let eq_band_mid = use_signal(|| 0.0_f64);
    let eq_band_high_mid = use_signal(|| 0.0_f64);
    let eq_band_treble = use_signal(|| 0.0_f64);

    // Subtitles
    let mut sub_filename = use_signal(|| None::<String>);
    let mut sub_offset = use_signal(|| 0.0_f64); // -5.0 to +5.0 seconds
    let mut sub_size = use_signal(|| 22_i32); // 14 to 40 px
    let mut sub_color = use_signal(|| "#ffffff".to_string());
    let mut sub_bg_opacity = use_signal(|| 60_i32); // 0 to 100%
    let mut sub_outline = use_signal(|| "shadow".to_string()); // "shadow", "outline", "glow", "none"
    let mut sub_weight = use_signal(|| "bold".to_string()); // "normal", "bold"

    // Drawers / Panels: "subtitles", "audio_eq", "shortcuts"
    let mut drawer = use_signal(|| None::<&'static str>);

    // Image Viewer State
    let mut zoom = use_signal(|| 1.0_f64);
    let mut photo_edit_open = use_signal(|| false);
    let mut photo_filter = use_signal(|| "none"); // "none", "vivid", "mono", "warm"
    let mut photo_slideshow = use_signal(|| false);
    let photo_dims = use_signal(|| "— × —".to_string());

    let mut queue = use_signal(|| playlist.clone());
    let mut repeat_mode = use_signal(|| "off".to_string());
    let mut is_shuffle = use_signal(|| false);
    let mut dragged_index = use_signal(|| None::<usize>);

    let current_idx = queue.read().iter().position(|n| n == &filename);
    let prev_name = current_idx
        .and_then(|idx| idx.checked_sub(1))
        .and_then(|idx| queue.read().get(idx).cloned());
    let next_name = current_idx
        .and_then(|idx| queue.read().get(idx + 1).cloned());

    // Initialize Web Audio Engine (Gain 200%, DelayNode, BiquadFilter 5-Band EQ) on mount
    use_effect(move || {
        spawn(async move {
            let _ = document::eval(r#"
                window.__fastmojo_player = window.__fastmojo_player || {
                    audioCtx: null,
                    sourceNode: null,
                    gainNode: null,
                    delayNode: null,
                    filters: [],
                    init: function() {
                        let v = document.querySelector('.player-video');
                        if (!v) return;
                        try {
                            if (!this.audioCtx) {
                                let AudioCtx = window.AudioContext || window.webkitAudioContext;
                                if (AudioCtx) this.audioCtx = new AudioCtx();
                            }
                            if (this.audioCtx && !this.sourceNode) {
                                this.sourceNode = this.audioCtx.createMediaElementSource(v);
                                this.gainNode = this.audioCtx.createGain();
                                this.delayNode = this.audioCtx.createDelay(5.0);
                                let freqs = [60, 250, 1000, 4000, 12000];
                                let types = ['lowshelf', 'peaking', 'peaking', 'peaking', 'highshelf'];
                                this.filters = freqs.map((freq, i) => {
                                    let f = this.audioCtx.createBiquadFilter();
                                    f.type = types[i];
                                    f.frequency.value = freq;
                                    f.gain.value = 0;
                                    return f;
                                });
                                let last = this.sourceNode.connect(this.delayNode);
                                for (let f of this.filters) { last = last.connect(f); }
                                last.connect(this.gainNode).connect(this.audioCtx.destination);
                            }
                            if (this.audioCtx && this.audioCtx.state === 'suspended') {
                                this.audioCtx.resume();
                            }
                        } catch(e) {
                            console.warn("FastMojo Web Audio init:", e);
                        }
                    },
                    setVolume: function(percent) {
                        let gainVal = Math.max(0, percent / 100.0);
                        if (this.gainNode) {
                            this.gainNode.gain.value = gainVal;
                        } else {
                            let v = document.querySelector('.player-video');
                            if (v) v.volume = Math.min(1.0, gainVal);
                        }
                    },
                    setAudioDelay: function(sec) {
                        if (this.delayNode) {
                            this.delayNode.delayTime.value = Math.max(0, Math.min(5.0, sec));
                        }
                    },
                    setEqPreset: function(preset) {
                        let presets = {
                            'flat': [0, 0, 0, 0, 0],
                            'bass_boost': [8, 5, 1, 0, 0],
                            'vocal': [-2, 2, 7, 5, 1],
                            'cinema': [6, 3, -1, 4, 6],
                            'rock': [5, 3, -1, 3, 5],
                            'treble_boost': [-1, 0, 2, 6, 8]
                        };
                        let gains = presets[preset] || presets['flat'];
                        if (this.filters) {
                            gains.forEach((g, i) => {
                                if (this.filters[i]) this.filters[i].gain.value = g;
                            });
                        }
                    },
                    setEqBand: function(bandIdx, db) {
                        if (this.filters && this.filters[bandIdx]) {
                            this.filters[bandIdx].gain.value = db;
                        }
                    },
                    takeScreenshot: function(title) {
                        let v = document.querySelector('.player-video');
                        if (!v || !v.videoWidth || !v.videoHeight) return;
                        let canvas = document.createElement('canvas');
                        canvas.width = v.videoWidth;
                        canvas.height = v.videoHeight;
                        let ctx = canvas.getContext('2d', { alpha: false, willReadFrequently: false });
                        if (ctx) {
                            ctx.imageSmoothingEnabled = true;
                            ctx.imageSmoothingQuality = 'high';
                            ctx.drawImage(v, 0, 0, canvas.width, canvas.height);
                            canvas.toBlob(function(blob) {
                                if (!blob) return;
                                let url = URL.createObjectURL(blob);
                                let a = document.createElement('a');
                                let safeTitle = (title || 'movie').replace(/[^a-zA-Z0-9._-]/g, '_');
                                let curTime = Math.floor(v.currentTime);
                                let mins = Math.floor(curTime / 60);
                                let secs = curTime % 60;
                                a.download = safeTitle + '_master_' + canvas.width + 'x' + canvas.height + '_' + mins + 'm' + secs + 's.png';
                                a.href = url;
                                a.click();
                                setTimeout(function() { URL.revokeObjectURL(url); }, 15000);
                            }, 'image/png');
                        }
                    },
                    origCues: null,
                    setSubOffset: function(offsetSec) {
                        let v = document.querySelector('.player-video');
                        if (!v || !v.textTracks || !v.textTracks[0]) return;
                        let track = v.textTracks[0];
                        if (!track.cues) return;
                        if (!this.origCues || this.origCues.length !== track.cues.length) {
                            this.origCues = [];
                            for (let i = 0; i < track.cues.length; i++) {
                                this.origCues.push({ start: track.cues[i].startTime, end: track.cues[i].endTime });
                            }
                        }
                        for (let i = 0; i < track.cues.length; i++) {
                            if (this.origCues[i]) {
                                track.cues[i].startTime = Math.max(0, this.origCues[i].start + offsetSec);
                                track.cues[i].endTime = Math.max(0, this.origCues[i].end + offsetSec);
                            }
                        }
                    },
                    updateSubStyle: function(size, color, bgOpacity, outline, weight) {
                        let style = document.getElementById('sub-custom-style') || document.createElement('style');
                        style.id = 'sub-custom-style';
                        let alpha = (bgOpacity / 100.0).toFixed(2);
                        let shadowCss = 'none';
                        if (outline === 'shadow') {
                            shadowCss = '0 2px 4px rgba(0,0,0,0.9), 0 0 2px rgba(0,0,0,0.9)';
                        } else if (outline === 'outline') {
                            shadowCss = '-1.5px -1.5px 0 #000, 1.5px -1.5px 0 #000, -1.5px 1.5px 0 #000, 1.5px 1.5px 0 #000, 0 2px 4px rgba(0,0,0,0.8)';
                        } else if (outline === 'glow') {
                            shadowCss = '0 0 8px rgba(0,0,0,0.95), 0 0 12px rgba(0,0,0,0.8)';
                        }
                        let fontWeight = weight === 'bold' ? '700' : '500';
                        style.innerHTML = 'video::cue { font-size: ' + size + 'px !important; color: ' + color + ' !important; background-color: rgba(0, 0, 0, ' + alpha + ') !important; text-shadow: ' + shadowCss + ' !important; font-weight: ' + fontWeight + ' !important; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif !important; line-height: 1.35 !important; }';
                        if (!document.getElementById('sub-custom-style')) {
                            document.head.appendChild(style);
                        }
                    },
                    updateMetaBadge: function() {
                        let v = document.querySelector('.player-video');
                        let b = document.getElementById('theatre-live-meta');
                        if (v && b && v.videoWidth && v.videoHeight) {
                            let w = v.videoWidth;
                            let h = v.videoHeight;
                            let q = h >= 2160 ? '4K UHD' : (h >= 1440 ? '2K QHD' : (h >= 1080 ? '1080p FHD' : (h >= 720 ? '720p HD' : h + 'p')));
                            let dur = Math.floor(v.duration || 0);
                            let hours = Math.floor(dur / 3600);
                            let mins = Math.floor((dur % 3600) / 60);
                            let secs = dur % 60;
                            let durStr = (hours > 0 ? hours + 'h ' : '') + mins + 'm ' + secs + 's';
                            b.innerText = q + ' (' + w + '×' + h + ') • ' + durStr;
                            b.style.display = 'inline-flex';
                        }
                    }
                };
                window.__fastmojo_player.init();
                let vMeta = document.querySelector('.player-video');
                if (vMeta) {
                    vMeta.addEventListener('loadedmetadata', function() {
                        if (window.__fastmojo_player) window.__fastmojo_player.updateMetaBadge();
                    });
                    if (vMeta.readyState >= 1 && window.__fastmojo_player) {
                        window.__fastmojo_player.updateMetaBadge();
                    }
                }

                // Auto-hide HUD on inactivity
                let root = document.getElementById('fastmojo-theatre-root');
                if (root) {
                    let hideTimer = null;
                    let resetTimer = function() {
                        root.classList.remove('hud-hidden');
                        clearTimeout(hideTimer);
                        let v = document.querySelector('.player-video');
                        if (v && !v.paused && !root.classList.contains('is-locked')) {
                            hideTimer = setTimeout(function() {
                                root.classList.add('hud-hidden');
                            }, 2500);
                        }
                    };
                    root.onmousemove = resetTimer;
                    root.onclick = resetTimer;
                    resetTimer();

                    let updateFs = function() {
                        let isFs = !!(document.fullscreenElement || document.webkitFullscreenElement || document.mozFullScreenElement);
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) {
                            if (isFs) {
                                r.classList.add('is-fullscreen');
                                r.classList.add('is-expanded');
                            } else {
                                r.classList.remove('is-fullscreen');
                                r.classList.remove('is-expanded');
                            }
                        }
                        let bar = document.getElementById('theatre-status-meta-bar');
                        if (bar) {
                            bar.style.display = isFs ? 'none' : 'flex';
                        }
                    };
                    document.addEventListener('fullscreenchange', updateFs);
                    document.addEventListener('webkitfullscreenchange', updateFs);
                    document.addEventListener('mozfullscreenchange', updateFs);
                    window.addEventListener('resize', updateFs);
                    updateFs();
                }

                // Scrubber & time readout
                let v = document.querySelector('.player-video');
                if (v) {
                    let fmt = function(sec) {
                        sec = Math.floor(sec || 0);
                        let h = Math.floor(sec / 3600);
                        let m = Math.floor((sec % 3600) / 60);
                        let s = sec % 60;
                        let p = function(n) { return (n < 10 ? '0' : '') + n; };
                        return h > 0 ? (h + ':' + p(m) + ':' + p(s)) : (p(m) + ':' + p(s));
                    };
                    let updateMeta = function() {
                        if (v.videoWidth && v.videoHeight) {
                            let resBadge = document.getElementById('theatre-live-resolution');
                            if (resBadge) {
                                resBadge.innerText = v.videoWidth + ' × ' + v.videoHeight;
                                resBadge.style.display = 'inline-flex';
                            }
                        }
                    };
                    v.onloadedmetadata = updateMeta;
                    setTimeout(updateMeta, 400);

                    v.ontimeupdate = function() {
                        let cur = v.currentTime || 0;
                        let dur = v.duration || 0;
                        let rem = Math.max(0, dur - cur);
                        let pct = dur > 0 ? (cur / dur) * 100 : 0;
                        let fill = document.getElementById('theatre-progress-fill');
                        if (fill) fill.style.width = pct + '%';
                        let thumb = document.getElementById('theatre-scrubber-thumb');
                        if (thumb) thumb.style.left = pct + '%';
                        let curTxt = document.getElementById('theatre-cur-time');
                        if (curTxt) curTxt.innerText = fmt(cur);
                        let remTxt = document.getElementById('theatre-rem-time');
                        if (remTxt) remTxt.innerText = '-' + fmt(rem);
                        updateMeta();
                    };
                    v.onplay = function() {
                        let btn = document.getElementById('theatre-play-btn');
                        if (btn) btn.classList.add('is-playing');
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) r.classList.remove('hud-hidden');
                    };
                    v.onpause = function() {
                        let btn = document.getElementById('theatre-play-btn');
                        if (btn) btn.classList.remove('is-playing');
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) r.classList.remove('hud-hidden');
                    };
                }
            "#);
        });
    });

    // Helper filters string based on Night Mode and HW+ mode
    let filter_style = if night_mode() {
        "sepia(28%) brightness(85%) contrast(92%)"
    } else if hw_mode() == "HW+" {
        "contrast(108%) saturate(106%) brightness(102%)"
    } else {
        "none"
    };

    let transform_style = format!(
        "rotate({}deg) scaleX({})",
        rotation(),
        if mirror_mode() { -1 } else { 1 }
    );

    let (video_object_fit, video_aspect_style) = match aspect_ratio().as_str() {
        "cover" => ("cover", "width: 100%; height: 100%;"),
        "1.43" => ("fill", "aspect-ratio: 1.43 / 1; max-width: 100%; max-height: 100%; width: auto; height: auto;"),
        "16:9" => ("fill", "aspect-ratio: 16 / 9; max-width: 100%; max-height: 100%; width: auto; height: auto;"),
        "4:3" => ("fill", "aspect-ratio: 4 / 3; max-width: 100%; max-height: 100%; width: auto; height: auto;"),
        "21:9" => ("fill", "aspect-ratio: 21 / 9; max-width: 100%; max-height: 100%; width: auto; height: auto;"),
        _ => ("contain", "width: 100%; height: 100%;"),
    };

    let preview_shadow = match sub_outline().as_str() {
        "outline" => "-1.5px -1.5px 0 #000, 1.5px -1.5px 0 #000, -1.5px 1.5px 0 #000, 1.5px 1.5px 0 #000, 0 2px 4px rgba(0,0,0,0.8)",
        "glow" => "0 0 8px rgba(0,0,0,0.95), 0 0 12px rgba(0,0,0,0.8)",
        "none" => "none",
        _ => "0 2px 4px rgba(0,0,0,0.9), 0 0 2px rgba(0,0,0,0.9)",
    };

    let bg_alpha = (sub_bg_opacity() as f64) / 100.0;
    let weight_val = if sub_weight() == "bold" { "700" } else { "500" };
    let preview_style = format!(
        "font-size: {}px; color: {}; background-color: rgba(0, 0, 0, {:.2}); text-shadow: {}; font-weight: {};",
        sub_size(), sub_color(), bg_alpha, preview_shadow, weight_val
    );

    let apply_sub_style = move |size: i32, color: String, opacity: i32, outline: String, weight: String| {
        spawn(async move {
            let _ = document::eval(&format!(
                "if (window.__fastmojo_player && window.__fastmojo_player.updateSubStyle) window.__fastmojo_player.updateSubStyle({size}, '{color}', {opacity}, '{outline}', '{weight}');"
            ));
        });
    };

    let key_prev = prev_name.clone();
    let key_next = next_name.clone();
    let slideshow_next = next_name.clone();

    rsx! {
        div {
            class: "media-player-overlay",
            tabindex: 0,
            onkeydown: move |e| {
                if screen_locked() {
                    // When locked, only unlock shortcut (K or Esc) works
                    if e.key() == Key::Character("k".to_string()) || e.key() == Key::Character("K".to_string()) {
                        screen_locked.set(false);
                    }
                    return;
                }
                match e.key() {
                    Key::Escape => {
                        if drawer.read().is_some() {
                            drawer.set(None);
                        } else if is_expanded() {
                            is_expanded.set(false);
                            spawn(async move {
                                let _ = document::eval(
                                    "if (document.fullscreenElement) document.exitFullscreen().catch(function(){});
                                     let bar = document.getElementById('theatre-status-meta-bar');
                                     if (bar) bar.style.display = 'flex';
                                     let el = document.getElementById('fastmojo-theatre-root');
                                     if (el) { el.classList.remove('is-fullscreen'); el.classList.remove('is-expanded'); }"
                                );
                            });
                        } else {
                            spawn(async move {
                                let mut eval = document::eval(
                                    "if (document.fullscreenElement) { document.exitFullscreen(); return true; } return false;"
                                );
                                if let Ok(was_fs) = eval.recv::<bool>().await {
                                    if !was_fs {
                                        on_close.call(());
                                    }
                                } else {
                                    on_close.call(());
                                }
                            });
                        }
                    }
                    Key::Character(ref c) if c == " " => {
                        spawn(async move {
                            let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { if (v.paused) v.play(); else v.pause(); }");
                        });
                    }
                    Key::ArrowLeft => {
                        if is_image {
                            if let Some(ref p) = key_prev {
                                on_select.call(p.clone());
                            }
                        } else {
                            spawn(async move {
                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime -= 5;");
                            });
                        }
                    }
                    Key::ArrowRight => {
                        if is_image {
                            if let Some(ref n) = key_next {
                                on_select.call(n.clone());
                            }
                        } else {
                            spawn(async move {
                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime += 5;");
                            });
                        }
                    }
                    Key::Character(ref c) if c == "j" || c == "J" => {
                        spawn(async move {
                            let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime -= 10;");
                        });
                    }
                    Key::Character(ref c) if c == "l" || c == "L" => {
                        spawn(async move {
                            let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime += 10;");
                        });
                    }
                    Key::ArrowUp => {
                        let new_v = (volume() + 10.0).min(200.0);
                        volume.set(new_v);
                        spawn(async move {
                            let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setVolume({new_v});"));
                        });
                    }
                    Key::ArrowDown => {
                        let new_v = (volume() - 10.0).max(0.0);
                        volume.set(new_v);
                        spawn(async move {
                            let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setVolume({new_v});"));
                        });
                    }
                    Key::Character(ref c) if c == "m" || c == "M" => {
                        spawn(async move {
                            let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.muted = !v.muted;");
                        });
                    }
                    Key::Character(ref c) if c == "f" || c == "F" => {
                        let next = !is_expanded();
                        is_expanded.set(next);
                        spawn(async move {
                            let _ = document::eval(
                                "let el = document.getElementById('fastmojo-theatre-root');
                                 let bar = document.getElementById('theatre-status-meta-bar');
                                 if (el) {
                                     if (document.fullscreenElement) {
                                         document.exitFullscreen().catch(function(){});
                                         if (bar) bar.style.display = 'flex';
                                         el.classList.remove('is-fullscreen');
                                         el.classList.remove('is-expanded');
                                     } else {
                                         el.requestFullscreen().catch(function(){});
                                         if (bar) bar.style.display = 'none';
                                         el.classList.add('is-fullscreen');
                                         el.classList.add('is-expanded');
                                     }
                                 }"
                            );
                        });
                    }
                    Key::Character(ref c) if c == "s" || c == "S" => {
                        let fn_copy = filename.clone();
                        spawn(async move {
                            let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.takeScreenshot('{fn_copy}');"));
                        });
                    }
                    Key::Character(ref c) if c == "k" || c == "K" => {
                        screen_locked.set(true);
                    }
                    Key::Character(ref c) if c == "n" || c == "N" => {
                        night_mode.set(!night_mode());
                    }
                    Key::Character(ref c) if c == "r" || c == "R" => {
                        rotation.set((rotation() + 90) % 360);
                    }
                    _ => {}
                }
            },
            onclick: move |_| {
                if !screen_locked() && drawer.read().is_none() {
                    // background click
                }
            },

            div {
                id: "fastmojo-theatre-root",
                class: if screen_locked() { "player-theatre-root is-locked" } else { "player-theatre-root" },
                onclick: move |e| e.stop_propagation(),

                if is_video {
                    div {
                        class: "theatre-video-stage",
                        onclick: move |_| {
                            if !screen_locked() {
                                spawn(async move {
                                    let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { if (v.paused) v.play(); else v.pause(); }");
                                });
                            }
                        },
                        ondoubleclick: move |_| {
                            if !screen_locked() {
                                let next = !is_expanded();
                                is_expanded.set(next);
                                spawn(async move {
                                    let _ = document::eval(
                                        "let el = document.getElementById('fastmojo-theatre-root');
                                         let bar = document.getElementById('theatre-status-meta-bar');
                                         if (el) {
                                             if (document.fullscreenElement) {
                                                 document.exitFullscreen().catch(function(){});
                                                 if (bar) bar.style.display = 'flex';
                                                 el.classList.remove('is-fullscreen');
                                                 el.classList.remove('is-expanded');
                                             } else {
                                                 el.requestFullscreen().catch(function(){});
                                                 if (bar) bar.style.display = 'none';
                                                 el.classList.add('is-fullscreen');
                                                 el.classList.add('is-expanded');
                                             }
                                         }"
                                    );
                                });
                            }
                        },

                        video {
                            key: "{url}",
                            src: "{url}",
                            autoplay: true,
                            loop: loop_mode() || repeat_mode() == "one",
                            class: "player-video",
                            style: "object-fit: {video_object_fit}; {video_aspect_style} filter: {filter_style}; transform: {transform_style}; transition: transform 200ms ease, aspect-ratio 200ms ease;",
                            onended: {
                                let next_track = next_name.clone();
                                let on_select = on_select.clone();
                                let queue = queue.clone();
                                let fn_current = filename.clone();
                                move |_| {
                                    if repeat_mode() == "one" {
                                        // Loop handled
                                    } else if is_shuffle() {
                                        let q = queue.read().clone();
                                        if q.len() > 1 {
                                            let others: Vec<_> = q.into_iter().filter(|n| n != &fn_current).collect();
                                            if let Some(pick) = others.first() {
                                                on_select.call(pick.clone());
                                            }
                                        }
                                    } else if let Some(nxt) = next_track.as_ref() {
                                        on_select.call(nxt.clone());
                                    } else if repeat_mode() == "all" {
                                        if let Some(first) = queue.read().first() {
                                            on_select.call(first.clone());
                                        }
                                    }
                                }
                            },
                        }

                        // Screen Lock Shield (100% transparent, 0 quality loss, unlock at bottom)
                        if screen_locked() {
                            div { class: "screen-lock-shield",
                                onclick: move |e| e.stop_propagation(),
                                button {
                                    class: "unlock-screen-button",
                                    title: "Click to Unlock Controls (or press K)",
                                    onclick: move |_| screen_locked.set(false),
                                    Icon { kind: IconKind::Unlock, size: 16 }
                                    span { "Tap to Unlock" }
                                }
                            }
                        }
                    }

                    // Top Floating HUD Bar (Preserved in Fullscreen!)
                    if !screen_locked() {
                        div { class: "hud-top-bar",
                            onclick: move |e| e.stop_propagation(),
                            div { class: "hud-top-left",
                                button {
                                    id: "theatre-back-btn",
                                    class: "icon-button sm",
                                    title: "Back / Exit (Esc)",
                                    onclick: move |_| {
                                        if is_expanded() {
                                            is_expanded.set(false);
                                            spawn(async move {
                                                let _ = document::eval(
                                                    "if (document.fullscreenElement) document.exitFullscreen().catch(function(){});
                                                     let bar = document.getElementById('theatre-status-meta-bar');
                                                     if (bar) bar.style.display = 'flex';
                                                     let el = document.getElementById('fastmojo-theatre-root');
                                                     if (el) { el.classList.remove('is-fullscreen'); el.classList.remove('is-expanded'); }"
                                                );
                                            });
                                        } else {
                                            on_close.call(());
                                        }
                                    },
                                    Icon { kind: IconKind::ChevronLeft, size: 18 }
                                }
                                if is_local {
                                    span {
                                        class: "stream-tag-minimal",
                                        title: "Direct Local Stream: Zero network upload, zero latency playback directly from device disk",
                                        span { class: "stream-dot-pulse" }
                                        span { "Direct Play" }
                                    }
                                } else {
                                    span {
                                        class: "stream-tag-server",
                                        title: "Server Stream: Streaming from remote workspace storage",
                                        span { class: "stream-dot-server" }
                                        span { "Server Stream" }
                                    }
                                }
                            }

                            div { class: "hud-top-center",
                                div { class: "hud-movie-title", title: "{filename}", "{filename}" }
                            }

                            div { class: "hud-top-right",
                                // Decoder selector
                                div { class: "decoder-badge-group", title: "Select Decoder Mode (HW: GPU Hardware, HW+: Enhanced Contrast/Shaders, SW: Software Compatibility)",
                                    for &mode in &["HW", "HW+", "SW"] {
                                        button {
                                            key: "{mode}",
                                            class: if hw_mode() == mode { "decoder-pill active" } else { "decoder-pill" },
                                            onclick: move |_| hw_mode.set(mode),
                                            "{mode}"
                                        }
                                    }
                                }
                                button {
                                    class: "hud-round-btn",
                                    title: "Screen Lock (Kid Lock) - Hides all controls and blocks touches (K)",
                                    onclick: move |_| screen_locked.set(true),
                                    Icon { kind: IconKind::Lock, size: 16 }
                                }
                            }
                        }

                        // Bottom Floating HUD Hub (3-Tier Categorized Structure)
                        div { class: "hud-bottom-hub",
                            onclick: move |e| e.stop_propagation(),

                            // Tier 1: Scrubber Lane (Full Width, flanked by Current Time & Remaining Time)
                            div { class: "theatre-scrubber-lane",
                                span { id: "theatre-cur-time", class: "theatre-time-badge time-current", "00:00" }
                                div {
                                    id: "theatre-track-wrapper",
                                    class: "theatre-track-wrapper",
                                    title: "Click to Seek",
                                    onclick: move |_| {
                                        spawn(async move {
                                            let _ = document::eval("let v = document.querySelector('.player-video'); let t = document.getElementById('theatre-track-wrapper'); if (v && t && event) { let rect = t.getBoundingClientRect(); let pct = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)); v.currentTime = pct * (v.duration || 0); }");
                                        });
                                    },
                                    div { id: "theatre-progress-fill", class: "theatre-progress-fill" }
                                    div { id: "theatre-scrubber-thumb", class: "theatre-scrubber-thumb" }
                                }
                                span { id: "theatre-rem-time", class: "theatre-time-badge time-remaining", "-00:00" }
                            }

                            // Tier 2: Primary Playback Controls Row (MX Player / Cinema Centered Hero Controls)
                            div { class: "theatre-primary-controls",
                                // Left cluster: Kid Screen Lock & Volume Boost Slider
                                div { class: "playback-left-cluster",
                                    button {
                                        class: "hud-round-btn",
                                        title: "Screen Lock (Kid Lock) - Hides all controls and blocks touches (K)",
                                        onclick: move |_| screen_locked.set(true),
                                        Icon { kind: IconKind::Lock, size: 16 }
                                    }
                                    div { class: "volume-slider-group",
                                        button {
                                            class: "volume-mute-btn",
                                            title: "Mute / Unmute (M)",
                                            onclick: move |_| {
                                                is_muted.set(!is_muted());
                                                spawn(async move {
                                                    let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.muted = !v.muted;");
                                                });
                                            },
                                            if is_muted() {
                                                Icon { kind: IconKind::VolumeMute, size: 18 }
                                            } else {
                                                Icon { kind: IconKind::Volume, size: 18 }
                                            }
                                        }
                                        input {
                                            class: "volume-boost-slider",
                                            r#type: "range",
                                            min: "0",
                                            max: "200",
                                            step: "5",
                                            value: "{volume()}",
                                            oninput: move |e| {
                                                if let Ok(val) = e.value().parse::<f64>() {
                                                    volume.set(val);
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setVolume({val});"));
                                                    });
                                                }
                                            },
                                        }
                                        span {
                                            class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                            if volume() > 100.0 {
                                                "{volume():.0}% 🔥"
                                            } else {
                                                "{volume():.0}%"
                                            }
                                        }
                                    }
                                }

                                // Center Hero cluster: Rewind, Prev, Hero Play/Pause, Next, Forward
                                div { class: "playback-center-cluster",
                                    if let Some(prev) = prev_name.clone() {
                                        button {
                                            class: "hud-round-btn",
                                            title: "Previous in Playlist",
                                            onclick: move |_| on_select.call(prev.clone()),
                                            Icon { kind: IconKind::ChevronLeft, size: 16 }
                                        }
                                    }
                                    button {
                                        class: "hud-round-btn",
                                        title: "Rewind 10 seconds (J / ←)",
                                        onclick: move |_| {
                                            spawn(async move {
                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime -= 10;");
                                            });
                                        },
                                        Icon { kind: IconKind::Rewind10, size: 20 }
                                    }
                                    button {
                                        id: "theatre-play-btn",
                                        class: "play-pause-btn is-playing",
                                        title: "Play / Pause (Space)",
                                        onclick: move |_| {
                                            spawn(async move {
                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { if (v.paused) v.play(); else v.pause(); }");
                                            });
                                        },
                                        span { class: "play-icon", Icon { kind: IconKind::Play, size: 20 } }
                                        span { class: "pause-icon", Icon { kind: IconKind::Pause, size: 20 } }
                                    }
                                    button {
                                        class: "hud-round-btn",
                                        title: "Forward 10 seconds (L / →)",
                                        onclick: move |_| {
                                            spawn(async move {
                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime += 10;");
                                            });
                                        },
                                        Icon { kind: IconKind::Forward10, size: 20 }
                                    }
                                    if let Some(next) = next_name.clone() {
                                        button {
                                            class: "hud-round-btn",
                                            title: "Next in Playlist",
                                            onclick: move |_| on_select.call(next.clone()),
                                            Icon { kind: IconKind::ChevronRight, size: 16 }
                                        }
                                    }
                                }

                                // Right cluster: Aspect Ratio, Snapshot Camera & Fullscreen
                                div { class: "playback-right-cluster",
                                    button {
                                        class: "theatre-pill-btn",
                                        title: "Cycle Aspect Ratio (Fit, Fill, 1.43:1 IMAX, 16:9, 4:3, 21:9)",
                                        onclick: move |_| {
                                            let next_ar = match aspect_ratio().as_str() {
                                                "contain" => "cover",
                                                "cover" => "1.43",
                                                "1.43" => "16:9",
                                                "16:9" => "4:3",
                                                "4:3" => "21:9",
                                                _ => "contain",
                                            };
                                            aspect_ratio.set(next_ar.to_string());
                                        },
                                        Icon { kind: IconKind::AspectRatio, size: 16 }
                                        span {
                                            match aspect_ratio().as_str() {
                                                "contain" => "Fit",
                                                "cover" => "Fill",
                                                "1.43" => "1.43:1 IMAX",
                                                "16:9" => "16:9",
                                                "4:3" => "4:3",
                                                "21:9" => "21:9",
                                                _ => "Fit",
                                            }
                                        }
                                    }
                                    button {
                                        class: "hud-round-btn",
                                        title: "Capture High-Res Frame Snapshot (S)",
                                        onclick: {
                                            let fn_copy = filename.clone();
                                            move |_| {
                                                let fn_str = fn_copy.clone();
                                                spawn(async move {
                                                    let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.takeScreenshot('{fn_str}');"));
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Camera, size: 18 }
                                    }
                                    button {
                                        id: "theatre-fullscreen-btn",
                                        class: "hud-round-btn",
                                        title: if is_expanded() { "Restore Window (Esc / F)" } else { "Expand to Fullscreen (F)" },
                                        onclick: move |_| {
                                            let next = !is_expanded();
                                            is_expanded.set(next);
                                            spawn(async move {
                                                let _ = document::eval(
                                                    "let el = document.getElementById('fastmojo-theatre-root');
                                                     let bar = document.getElementById('theatre-status-meta-bar');
                                                     if (el) {
                                                         if (document.fullscreenElement) {
                                                             document.exitFullscreen().catch(function(){});
                                                             if (bar) bar.style.display = 'flex';
                                                             el.classList.remove('is-fullscreen');
                                                             el.classList.remove('is-expanded');
                                                         } else {
                                                             el.requestFullscreen().catch(function(){});
                                                             if (bar) bar.style.display = 'none';
                                                             el.classList.add('is-fullscreen');
                                                             el.classList.add('is-expanded');
                                                         }
                                                     }"
                                                );
                                            });
                                        },
                                        if is_expanded() {
                                            Icon { kind: IconKind::Minimize, size: 18 }
                                        } else {
                                            Icon { kind: IconKind::Maximize, size: 18 }
                                        }
                                    }
                                }
                            }

                            // Tier 3: TV/Cinema Quick Pill Control Bar (Vanish completely when expanded!)
                            if !is_expanded() {
                                div {
                                    id: "theatre-status-meta-bar",
                                    class: "theatre-status-meta-bar",
                                div { class: "theatre-pill-row",
                                    // Info Pill [ ℹ Info ]
                                    button {
                                        class: if drawer() == Some("details") { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Stream & File Info Inspector",
                                        onclick: move |_| {
                                            if drawer() == Some("details") { drawer.set(None); } else { drawer.set(Some("details")); }
                                        },
                                        Icon { kind: IconKind::InfoCircle, size: 15 }
                                        span { "Info" }
                                    }
                                    // Audio & EQ Pill [ 🔊 Audio & EQ ]
                                    button {
                                        class: if drawer() == Some("audio_eq") { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "5-Band Audio Equalizer & Audio Track Sync",
                                        onclick: move |_| {
                                            if drawer() == Some("audio_eq") { drawer.set(None); } else { drawer.set(Some("audio_eq")); }
                                        },
                                        Icon { kind: IconKind::Sliders, size: 15 }
                                        span { "Audio & EQ" }
                                    }
                                    // Subtitles Pill [ 🗩 Subtitles ]
                                    button {
                                        class: if drawer() == Some("subtitles") { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Load Subtitles & Adjust Delay Slider",
                                        onclick: move |_| {
                                            if drawer() == Some("subtitles") { drawer.set(None); } else { drawer.set(Some("subtitles")); }
                                        },
                                        Icon { kind: IconKind::Subtitles, size: 15 }
                                        span {
                                            if let Some(sub) = sub_filename.read().as_ref() {
                                                "Subtitles: {sub}"
                                            } else {
                                                "Subtitles"
                                            }
                                        }
                                    }
                                    // Queue Pill [ 📑 Queue ]
                                    button {
                                        class: if drawer() == Some("queue") { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Playback Queue & Playlist Reorder",
                                        onclick: move |_| {
                                            if drawer() == Some("queue") { drawer.set(None); } else { drawer.set(Some("queue")); }
                                        },
                                        Icon { kind: IconKind::Playlist, size: 15 }
                                        span { "Queue ({queue.read().len()})" }
                                    }
                                    // Video Format & Specs Badge [ 🎦 Video: MP4 • 1080p ]
                                    div { class: "theatre-pill-badge",
                                        Icon { kind: IconKind::Media, size: 14 }
                                        span { "Video: {ext_badge_text}" }
                                        span { id: "theatre-live-resolution", style: "display: none;", "1080p" }
                                        span { "• {size_badge_text}" }
                                    }
                                }

                                div { class: "theatre-pill-row",
                                    // Speed Selector
                                    div { class: "speed-selector-group",
                                        Icon { kind: IconKind::Speedometer, size: 14 }
                                        select {
                                            class: "speed-select-native",
                                            title: "Playback Speed",
                                            value: "{playback_rate()}",
                                            onchange: move |e| {
                                                if let Ok(rate) = e.value().parse::<f64>() {
                                                    playback_rate.set(rate);
                                                    spawn(async move {
                                                        let _ = document::eval(&format!(
                                                            "let v = document.querySelector('.player-video'); if (v) v.playbackRate = {rate};"
                                                        ));
                                                    });
                                                }
                                            },
                                            option { value: "0.5", "0.5x" }
                                            option { value: "0.75", "0.75x" }
                                            option { value: "1.0", "1.0x" }
                                            option { value: "1.25", "1.25x" }
                                            option { value: "1.5", "1.5x" }
                                            option { value: "2.0", "2.0x" }
                                        }
                                    }
                                    // Rotate 90°
                                    button {
                                        class: "theatre-pill-btn",
                                        title: "Rotate Screen 90° (R)",
                                        onclick: move |_| rotation.set((rotation() + 90) % 360),
                                        Icon { kind: IconKind::Rotate, size: 14 }
                                        span { "{rotation()}°" }
                                    }
                                    // Mirror Video
                                    button {
                                        class: if mirror_mode() { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Mirror Video Horizontally",
                                        onclick: move |_| mirror_mode.set(!mirror_mode()),
                                        Icon { kind: IconKind::FlipHorizontal, size: 14 }
                                        span { "Mirror" }
                                    }
                                    // Eye Comfort Night Mode
                                    button {
                                        class: if night_mode() { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Night Mode Eye Comfort",
                                        onclick: move |_| night_mode.set(!night_mode()),
                                        Icon { kind: IconKind::Moon, size: 14 }
                                        span { "Night" }
                                    }
                                    // Repeat Mode (Off, All, 1)
                                    button {
                                        class: if repeat_mode() != "off" { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Repeat Mode (Off / All / One)",
                                        onclick: move |_| {
                                            let nxt = match repeat_mode().as_str() {
                                                "off" => "all",
                                                "all" => "one",
                                                _ => "off",
                                            };
                                            repeat_mode.set(nxt.to_string());
                                        },
                                        Icon { kind: IconKind::Repeat, size: 14 }
                                        span {
                                            match repeat_mode().as_str() {
                                                "all" => "Repeat: All",
                                                "one" => "Repeat: 1",
                                                _ => "Repeat: Off",
                                            }
                                        }
                                    }
                                    // Shuffle Mode
                                    button {
                                        class: if is_shuffle() { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Toggle Playlist Shuffle",
                                        onclick: move |_| is_shuffle.set(!is_shuffle()),
                                        Icon { kind: IconKind::Shuffle, size: 14 }
                                        span { if is_shuffle() { "Shuffle: ON" } else { "Shuffle: OFF" } }
                                    }
                                    // Keyboard Shortcuts Modal Toggle
                                    button {
                                        class: if drawer() == Some("shortcuts") { "theatre-pill-btn active" } else { "theatre-pill-btn" },
                                        title: "Keyboard Shortcuts Guide (?)",
                                        onclick: move |_| {
                                            if drawer() == Some("shortcuts") { drawer.set(None); } else { drawer.set(Some("shortcuts")); }
                                        },
                                        Icon { kind: IconKind::Keyboard, size: 14 }
                                        span { "Keys" }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if is_audio {
                        div { class: "player-audio-stage",
                            div { class: "audio-artwork",
                                Icon { kind: IconKind::Music, size: 42 }
                            }
                            p { class: "audio-title", "{filename}" }
                            audio {
                                key: "{url}",
                                src: "{url}",
                                controls: true,
                                autoplay: true,
                                class: "player-audio-bar",
                            }

                            // Audio EQ & Volume controls
                            div { class: "video-quick-controls-bar", style: "margin-top: 16px; border-radius: var(--radius-md);",
                                div { class: "volume-slider-group",
                                    Icon { kind: IconKind::Volume, size: 16 }
                                    input {
                                        class: "volume-boost-slider",
                                        r#type: "range",
                                        min: "0",
                                        max: "200",
                                        step: "5",
                                        value: "{volume()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<f64>() {
                                                volume.set(val);
                                                spawn(async move {
                                                    let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setVolume({val});"));
                                                });
                                            }
                                        },
                                    }
                                    span {
                                        class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                        if volume() > 100.0 {
                                            "{volume():.0}% 🔥"
                                        } else {
                                            "{volume():.0}%"
                                        }
                                    }
                                }

                                button {
                                    class: "button secondary sm",
                                    onclick: move |_| drawer.set(Some("audio_eq")),
                                    Icon { kind: IconKind::Sliders, size: 14 }
                                    span { "Open Equalizer" }
                                }
                            }
                        }
                    } else if is_image {
                        {
                            let filter_css = match photo_filter() {
                                "vivid" => "contrast(1.14) saturate(1.22)",
                                "mono" => "grayscale(100%) contrast(1.08)",
                                "warm" => "sepia(24%) saturate(1.12) brightness(1.02)",
                                _ => "none",
                            };
                            let scale_x = if mirror_mode() { -zoom() } else { zoom() };
                            let scale_y = zoom();
                            let zoom_pct = (zoom() * 100.0).round() as i32;
                            let prev_img = prev_name.clone();
                            let next_img = next_name.clone();
                            let prev_img_stage = prev_name.clone();
                            let next_img_stage = next_name.clone();
                            let url_open = url.clone();

                            rsx! {
                                div { class: "photo-viewer-root",
                                    // Top Windows-11 Photos Style Action Bar
                                    div { class: "photo-top-bar",
                                        div { class: "photo-top-left",
                                            button {
                                                class: if photo_edit_open() { "photo-edit-pill active" } else { "photo-edit-pill" },
                                                title: "Quick Image Adjustments",
                                                onclick: move |_| photo_edit_open.set(!photo_edit_open()),
                                                Icon { kind: IconKind::Edit, size: 15 }
                                                span { "Edit" }
                                            }
                                            button {
                                                class: "photo-tool-btn",
                                                title: "Rotate 90° (R)",
                                                onclick: move |_| rotation.set((rotation() + 90) % 360),
                                                Icon { kind: IconKind::Rotate, size: 16 }
                                            }
                                            button {
                                                class: if mirror_mode() { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Flip Horizontal",
                                                onclick: move |_| mirror_mode.set(!mirror_mode()),
                                                Icon { kind: IconKind::FlipHorizontal, size: 16 }
                                            }
                                            a {
                                                class: "photo-tool-btn",
                                                href: "{url}",
                                                download: "{filename}",
                                                title: "Save / Download Image",
                                                Icon { kind: IconKind::Download, size: 16 }
                                            }
                                            button {
                                                class: "photo-tool-btn",
                                                title: "Print Image",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        let _ = document::eval("window.print();");
                                                    });
                                                },
                                                Icon { kind: IconKind::File, size: 16 }
                                            }
                                            button {
                                                class: if drawer() == Some("queue") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Image Gallery Queue",
                                                onclick: move |_| {
                                                    if drawer() == Some("queue") { drawer.set(None); } else { drawer.set(Some("queue")); }
                                                },
                                                Icon { kind: IconKind::Playlist, size: 16 }
                                            }
                                        }

                                        div { class: "photo-top-center",
                                            span { class: "photo-title", title: "{filename}", "{filename}" }
                                        }

                                        div { class: "photo-top-right",
                                            if let Some(p) = prev_img {
                                                button {
                                                    class: "photo-tool-btn",
                                                    title: "Previous Image (Left Arrow)",
                                                    onclick: move |_| on_select.call(p.clone()),
                                                    Icon { kind: IconKind::ChevronLeft, size: 16 }
                                                }
                                            }
                                            if let Some(n) = next_img {
                                                button {
                                                    class: "photo-tool-btn",
                                                    title: "Next Image (Right Arrow)",
                                                    onclick: move |_| on_select.call(n.clone()),
                                                    Icon { kind: IconKind::ChevronRight, size: 16 }
                                                }
                                            }
                                            button {
                                                class: "photo-openwith-pill",
                                                title: "Open raw image in browser tab",
                                                onclick: move |_| {
                                                    let target = url_open.clone();
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("window.open({target:?}, '_blank');"));
                                                    });
                                                },
                                                span { "Open raw" }
                                                Icon { kind: IconKind::ArrowUpRight, size: 14 }
                                            }
                                            button {
                                                class: "photo-tool-btn close-btn",
                                                title: "Close Viewer (Esc)",
                                                onclick: move |_| on_close.call(()),
                                                Icon { kind: IconKind::Close, size: 16 }
                                            }
                                        }
                                    }

                                    // Optional Inline Adjust Ribbon (toggled via "Edit")
                                    if photo_edit_open() {
                                        div { class: "photo-adjust-strip",
                                            span { class: "adjust-label", "Filters:" }
                                            for &(fid, flabel) in &[("none", "Original"), ("vivid", "Vivid"), ("mono", "Monochrome"), ("warm", "Warm Film")] {
                                                button {
                                                    key: "{fid}",
                                                    class: if photo_filter() == fid { "adjust-pill active" } else { "adjust-pill" },
                                                    onclick: move |_| photo_filter.set(fid),
                                                    "{flabel}"
                                                }
                                            }
                                            span { class: "adjust-sep" }
                                            button {
                                                class: "adjust-pill",
                                                onclick: move |_| rotation.set((rotation() + 270) % 360),
                                                "Rotate -90°"
                                            }
                                            button {
                                                class: "adjust-pill",
                                                onclick: move |_| {
                                                    zoom.set(1.0);
                                                    rotation.set(0);
                                                    mirror_mode.set(false);
                                                    photo_filter.set("none");
                                                },
                                                "Reset All"
                                            }
                                        }
                                    }

                                    // Main Photo Canvas Stage
                                    div { class: "photo-stage",
                                        if let Some(p) = prev_img_stage {
                                            button {
                                                class: "photo-nav-overlay prev",
                                                title: "Previous Image",
                                                onclick: move |_| on_select.call(p.clone()),
                                                Icon { kind: IconKind::ChevronLeft, size: 22 }
                                            }
                                        }

                                        img {
                                            id: "fastmojo-photo-img",
                                            key: "{url}",
                                            src: "{url}",
                                            alt: "{filename}",
                                            class: "photo-canvas-img",
                                            style: "transform: scale({scale_x}, {scale_y}) rotate({rotation}deg); filter: {filter_css};",
                                            onload: move |_| {
                                                let mut dims_sig = photo_dims.clone();
                                                spawn(async move {
                                                    let mut ev = document::eval("let im = document.getElementById('fastmojo-photo-img'); if (im && im.naturalWidth) dioxus.send(im.naturalWidth + ' × ' + im.naturalHeight);");
                                                    if let Ok(d) = ev.recv::<String>().await {
                                                        dims_sig.set(d);
                                                    }
                                                });
                                            },
                                        }

                                        if let Some(n) = next_img_stage {
                                            button {
                                                class: "photo-nav-overlay next",
                                                title: "Next Image",
                                                onclick: move |_| on_select.call(n.clone()),
                                                Icon { kind: IconKind::ChevronRight, size: 22 }
                                            }
                                        }
                                    }

                                    // Bottom Windows-11 Photos Style Status & Zoom Bar
                                    div { class: "photo-bottom-bar",
                                        div { class: "photo-bottom-left",
                                            button {
                                                class: if drawer() == Some("queue") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Toggle Library Filmstrip / Queue",
                                                onclick: move |_| {
                                                    if drawer() == Some("queue") { drawer.set(None); } else { drawer.set(Some("queue")); }
                                                },
                                                Icon { kind: IconKind::Playlist, size: 16 }
                                            }
                                            button {
                                                class: if photo_slideshow() { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Advance / Slideshow Next",
                                                onclick: {
                                                    let s_next = slideshow_next.clone();
                                                    move |_| {
                                                        let active = !photo_slideshow();
                                                        photo_slideshow.set(active);
                                                        if active {
                                                            let next_opt = s_next.clone().or_else(|| queue.read().first().cloned());
                                                            let on_sel = on_select.clone();
                                                            let ss_sig = photo_slideshow.clone();
                                                            spawn(async move {
                                                                if let Some(nxt) = next_opt {
                                                                    let mut ev = document::eval("setTimeout(function(){ dioxus.send('tick'); }, 2500);");
                                                                    if ev.recv::<String>().await.is_ok() && ss_sig() {
                                                                        on_sel.call(nxt);
                                                                    }
                                                                }
                                                            });
                                                        }
                                                    }
                                                },
                                                if photo_slideshow() {
                                                    Icon { kind: IconKind::Pause, size: 15 }
                                                } else {
                                                    Icon { kind: IconKind::Play, size: 15 }
                                                }
                                            }

                                            div { class: "photo-meta-strip",
                                                span { class: "photo-meta-fmt", "{ext_badge_text}" }
                                                span { class: "photo-meta-sep" }
                                                span { class: "photo-meta-item", title: "Resolution",
                                                    Icon { kind: IconKind::AspectRatio, size: 14 }
                                                    span { "{photo_dims}" }
                                                }
                                                span { class: "photo-meta-sep" }
                                                span { class: "photo-meta-item", title: "File Size",
                                                    Icon { kind: IconKind::Save, size: 14 }
                                                    span { "{size_badge_text}" }
                                                }
                                            }
                                        }

                                        div { class: "photo-bottom-right",
                                            button {
                                                class: if drawer() == Some("info") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "File Details",
                                                onclick: move |_| {
                                                    if drawer() == Some("info") { drawer.set(None); } else { drawer.set(Some("info")); }
                                                },
                                                Icon { kind: IconKind::InfoCircle, size: 16 }
                                            }
                                            button {
                                                class: if (zoom() - 1.0).abs() < 0.01 { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Reset Fit / 100%",
                                                onclick: move |_| {
                                                    if (zoom() - 1.0).abs() < 0.01 {
                                                        zoom.set(0.8);
                                                    } else {
                                                        zoom.set(1.0);
                                                    }
                                                },
                                                Icon { kind: IconKind::AspectRatio, size: 16 }
                                            }

                                            select {
                                                class: "photo-zoom-select",
                                                title: "Select Zoom Level",
                                                value: "{zoom_pct}",
                                                onchange: move |e| {
                                                    if let Ok(pct) = e.value().parse::<f64>() {
                                                        zoom.set((pct / 100.0).clamp(0.25, 4.0));
                                                    }
                                                },
                                                option { value: "{zoom_pct}", "{zoom_pct}%" }
                                                for &preset in &[25, 50, 75, 100, 125, 150, 200, 300, 400] {
                                                    if preset != zoom_pct {
                                                        option { key: "{preset}", value: "{preset}", "{preset}%" }
                                                    }
                                                }
                                            }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Zoom Out",
                                                onclick: move |_| zoom.set((zoom() - 0.15).max(0.25)),
                                                Icon { kind: IconKind::ZoomOut, size: 16 }
                                            }

                                            input {
                                                class: "photo-zoom-slider",
                                                r#type: "range",
                                                min: "25",
                                                max: "400",
                                                step: "5",
                                                value: "{zoom_pct}",
                                                oninput: move |e| {
                                                    if let Ok(pct) = e.value().parse::<f64>() {
                                                        zoom.set((pct / 100.0).clamp(0.25, 4.0));
                                                    }
                                                },
                                            }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Zoom In",
                                                onclick: move |_| zoom.set((zoom() + 0.15).min(4.0)),
                                                Icon { kind: IconKind::ZoomIn, size: 16 }
                                            }

                                            span { class: "photo-bar-divider" }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Toggle Fullscreen (F)",
                                                onclick: move |_| {
                                                    let next = !is_expanded();
                                                    is_expanded.set(next);
                                                    spawn(async move {
                                                        let _ = document::eval(
                                                            "let el = document.getElementById('fastmojo-theatre-root');
                                                             if (el) {
                                                                 if (document.fullscreenElement) {
                                                                     document.exitFullscreen().catch(function(){});
                                                                     el.classList.remove('is-fullscreen');
                                                                 } else {
                                                                     el.requestFullscreen().catch(function(){});
                                                                     el.classList.add('is-fullscreen');
                                                                 }
                                                             }"
                                                        );
                                                    });
                                                },
                                                if is_expanded() {
                                                    Icon { kind: IconKind::Minimize, size: 16 }
                                                } else {
                                                    Icon { kind: IconKind::Maximize, size: 16 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

            // Subtitles Drawer / Modal
            if drawer() == Some("subtitles") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::Subtitles, size: 18 }
                                span { "Subtitles & Synchronization" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            div {
                                label { class: "label", "Load Subtitle File (.srt, .vtt)" }
                                label { class: "button secondary sm", r#for: "load-subtitles-input",
                                    Icon { kind: IconKind::Folder, size: 14 }
                                    span {
                                        if let Some(n) = sub_filename.read().as_ref() {
                                            "Loaded: {n}"
                                        } else {
                                            "Browse Subtitle File (.srt, .vtt)"
                                        }
                                    }
                                }
                                input {
                                    class: "sr-only",
                                    id: "load-subtitles-input",
                                    r#type: "file",
                                    accept: ".srt,.vtt,text/plain",
                                    onchange: move |_| {
                                        spawn(async move {
                                            let mut eval = document::eval(r#"
                                                let el = document.getElementById("load-subtitles-input");
                                                if (el && el.files && el.files[0]) {
                                                    let file = el.files[0];
                                                    let reader = new FileReader();
                                                    reader.onload = function(e) {
                                                        let text = e.target.result;
                                                        if (!text.startsWith("WEBVTT")) {
                                                            text = "WEBVTT\n\n" + text.replace(/(\d{2}:\d{2}:\d{2}),(\d{3})/g, "$1.$2");
                                                        }
                                                        let blob = new Blob([text], { type: "text/vtt" });
                                                        let trackUrl = URL.createObjectURL(blob);
                                                        let v = document.querySelector('.player-video');
                                                        if (v) {
                                                            let old = v.querySelectorAll('track');
                                                            old.forEach(t => t.remove());
                                                            let track = document.createElement('track');
                                                            track.kind = 'subtitles';
                                                            track.label = file.name;
                                                            track.srclang = 'en';
                                                            track.src = trackUrl;
                                                            track.default = true;
                                                            v.appendChild(track);
                                                            if (track.track) track.track.mode = 'showing';
                                                        }
                                                        dioxus.send(file.name);
                                                    };
                                                    reader.readAsText(file);
                                                }
                                            "#);
                                            if let Ok(name) = eval.recv::<String>().await {
                                                sub_filename.set(Some(name));
                                                apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                            }
                                        });
                                    },
                                }
                            }

                            div {
                                div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 6px;",
                                    label { class: "label", style: "margin: 0;", "Subtitle Synchronization (Delay Offset)" }
                                    span { class: "sync-readout-pill", "{sub_offset():+0.2}s ({((sub_offset() * 1000.0) as i32):+}ms)" }
                                }
                                input {
                                    class: "input",
                                    r#type: "range",
                                    min: "-5.0",
                                    max: "5.0",
                                    step: "0.05",
                                    value: "{sub_offset()}",
                                    oninput: move |e| {
                                        if let Ok(val) = e.value().parse::<f64>() {
                                            sub_offset.set(val);
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({val});"
                                                ));
                                            });
                                        }
                                    },
                                }
                                div { class: "sync-button-group", style: "margin-top: 8px;",
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let n = (sub_offset() - 0.5).max(-5.0);
                                            sub_offset.set(n);
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                ));
                                            });
                                        },
                                        "-500ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let n = (sub_offset() - 0.1).max(-5.0);
                                            sub_offset.set(n);
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                ));
                                            });
                                        },
                                        "-100ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            sub_offset.set(0.0);
                                            spawn(async move {
                                                let _ = document::eval(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset(0.0);"
                                                );
                                            });
                                        },
                                        "Reset (0s)"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let n = (sub_offset() + 0.1).min(5.0);
                                            sub_offset.set(n);
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                ));
                                            });
                                        },
                                        "+100ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let n = (sub_offset() + 0.5).min(5.0);
                                            sub_offset.set(n);
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                ));
                                            });
                                        },
                                        "+500ms"
                                    }
                                }
                            }

                            // Live Interactive Subtitle Preview
                            div {
                                div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 4px;",
                                    label { class: "label", style: "margin: 0;", "Live Subtitle Preview" }
                                    span { class: "sync-readout-pill", "{sub_size()}px • {sub_color()}" }
                                }
                                div { class: "sub-preview-stage",
                                    div {
                                        class: "sub-preview-text",
                                        style: "{preview_style}",
                                        "The journey of a thousand miles begins with a single step."
                                    }
                                }
                            }

                            // Font Size & Background Opacity (Grid row)
                            div { class: "sub-options-row",
                                div {
                                    div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 4px;",
                                        label { class: "label", style: "margin: 0;", "Font Size" }
                                        span { style: "font-size: 0.78rem; font-weight: 700; color: #93c5fd;", "{sub_size()}px" }
                                    }
                                    input {
                                        class: "input",
                                        r#type: "range",
                                        min: "14",
                                        max: "40",
                                        step: "1",
                                        value: "{sub_size()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<i32>() {
                                                sub_size.set(val);
                                                apply_sub_style(val, sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                            }
                                        },
                                    }
                                }
                                div {
                                    div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 4px;",
                                        label { class: "label", style: "margin: 0;", "Background Box Opacity" }
                                        span { style: "font-size: 0.78rem; font-weight: 700; color: #93c5fd;", "{sub_bg_opacity()}%" }
                                    }
                                    input {
                                        class: "input",
                                        r#type: "range",
                                        min: "0",
                                        max: "100",
                                        step: "5",
                                        value: "{sub_bg_opacity()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<i32>() {
                                                sub_bg_opacity.set(val);
                                                apply_sub_style(sub_size(), sub_color(), val, sub_outline(), sub_weight());
                                            }
                                        },
                                    }
                                }
                            }

                            // Subtitle Font Color Palette & Picker
                            div {
                                label { class: "label", style: "margin-bottom: 6px;", "Font Color" }
                                div { class: "sub-color-swatches",
                                    for &(color_hex, color_name) in &[
                                        ("#ffffff", "White"),
                                        ("#ffeb3b", "Cinema Yellow"),
                                        ("#00e5ff", "Cyan"),
                                        ("#69f0ae", "Mint"),
                                        ("#ff80ab", "Pink"),
                                        ("#ffd180", "Amber"),
                                    ] {
                                        button {
                                            key: "{color_hex}",
                                            class: if sub_color() == color_hex { "sub-color-swatch active" } else { "sub-color-swatch" },
                                            style: "background-color: {color_hex};",
                                            title: "{color_name} ({color_hex})",
                                            onclick: move |_| {
                                                let c = color_hex.to_string();
                                                sub_color.set(c.clone());
                                                apply_sub_style(sub_size(), c, sub_bg_opacity(), sub_outline(), sub_weight());
                                            },
                                        }
                                    }
                                    div { class: "sub-custom-color-btn",
                                        input {
                                            class: "sub-color-picker-native",
                                            r#type: "color",
                                            value: "{sub_color()}",
                                            onchange: move |e| {
                                                let c = e.value();
                                                sub_color.set(c.clone());
                                                apply_sub_style(sub_size(), c, sub_bg_opacity(), sub_outline(), sub_weight());
                                            },
                                        }
                                        span { "Custom" }
                                    }
                                }
                            }

                            // Text Outline / Stroke & Font Weight (Grid row)
                            div { class: "sub-options-row",
                                div {
                                    label { class: "label", style: "margin-bottom: 6px;", "Text Outline & Shadow" }
                                    div { class: "sync-button-group",
                                        for &(out_val, out_name) in &[
                                            ("shadow", "Drop Shadow"),
                                            ("outline", "Black Stroke"),
                                            ("glow", "Dark Glow"),
                                            ("none", "Flat"),
                                        ] {
                                            button {
                                                key: "{out_val}",
                                                class: if sub_outline() == out_val { "sync-pill active" } else { "sync-pill" },
                                                onclick: move |_| {
                                                    let o = out_val.to_string();
                                                    sub_outline.set(o.clone());
                                                    apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), o, sub_weight());
                                                },
                                                "{out_name}"
                                            }
                                        }
                                    }
                                }
                                div {
                                    label { class: "label", style: "margin-bottom: 6px;", "Font Weight" }
                                    div { class: "sync-button-group",
                                        for &(wt_val, wt_name) in &[
                                            ("normal", "Regular"),
                                            ("bold", "Bold"),
                                        ] {
                                            button {
                                                key: "{wt_val}",
                                                class: if sub_weight() == wt_val { "sync-pill active" } else { "sync-pill" },
                                                onclick: move |_| {
                                                    let w = wt_val.to_string();
                                                    sub_weight.set(w.clone());
                                                    apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), sub_outline(), w);
                                                },
                                                "{wt_name}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Audio Tracks & Equalizer Drawer / Modal
            if drawer() == Some("audio_eq") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::Sliders, size: 18 }
                                span { "Audio Controls & 5-Band Equalizer" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            // 200% Super-Boost Readout
                            div {
                                label { class: "label", "Master Output Volume (Up to 200% Super-Boost)" }
                                div { class: "volume-slider-group", style: "width: 100%;",
                                    Icon { kind: IconKind::Volume, size: 18 }
                                    input {
                                        class: "volume-boost-slider",
                                        style: "flex: 1;",
                                        r#type: "range",
                                        min: "0",
                                        max: "200",
                                        step: "5",
                                        value: "{volume()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<f64>() {
                                                volume.set(val);
                                                spawn(async move {
                                                    let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setVolume({val});"));
                                                });
                                            }
                                        },
                                    }
                                    span {
                                        class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                        style: "font-size: 0.95rem;",
                                        if volume() > 100.0 {
                                            "{volume():.0}% 🔥 BOOST"
                                        } else {
                                            "{volume():.0}%"
                                        }
                                    }
                                }
                            }

                            // Audio Delay Synchronization
                            div {
                                label { class: "label", "Audio Delay / Lip-Sync Adjustment" }
                                div { class: "sync-button-group",
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() - 0.25).max(0.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "-250ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() - 0.05).max(0.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "-50ms"
                                    }
                                    span { class: "sync-readout-pill", "{audio_delay():.2}s" }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() + 0.05).min(5.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "+50ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() + 0.25).min(5.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "+250ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            audio_delay.set(0.0);
                                            spawn(async move {
                                                let _ = document::eval("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay(0);");
                                            });
                                        },
                                        "Sync (0s)"
                                    }
                                }
                            }

                            // Equalizer Presets
                            div {
                                label { class: "label", "Equalizer Presets" }
                                div { class: "filee-format-pills",
                                    for &(key, label_str) in &[
                                        ("flat", "Flat"),
                                        ("bass_boost", "Bass Boost"),
                                        ("vocal", "Vocal / Dialogue"),
                                        ("cinema", "Cinema Theatre"),
                                        ("rock", "Rock"),
                                        ("treble_boost", "Treble Boost"),
                                    ] {
                                        button {
                                            key: "{key}",
                                            class: if eq_preset() == key { "filee-pill active" } else { "filee-pill" },
                                            onclick: move |_| {
                                                eq_preset.set(key);
                                                spawn(async move {
                                                    let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setEqPreset('{key}');"));
                                                });
                                            },
                                            "{label_str}"
                                        }
                                    }
                                }
                            }

                            // 5-Band Equalizer Sliders
                            div {
                                label { class: "label", "5-Band Graphic Equalizer (dB)" }
                                div { style: "display: flex; flex-direction: column; gap: 10px;",
                                    EqBandSlider { label: "60 Hz", min: -12.0, max: 12.0, band_idx: 0, val: eq_band_bass }
                                    EqBandSlider { label: "250 Hz", min: -12.0, max: 12.0, band_idx: 1, val: eq_band_low_mid }
                                    EqBandSlider { label: "1 kHz", min: -12.0, max: 12.0, band_idx: 2, val: eq_band_mid }
                                    EqBandSlider { label: "4 kHz", min: -12.0, max: 12.0, band_idx: 3, val: eq_band_high_mid }
                                    EqBandSlider { label: "12 kHz", min: -12.0, max: 12.0, band_idx: 4, val: eq_band_treble }
                                }
                            }
                        }
                    }
                }
            }

            // Keyboard Shortcuts Modal
            if drawer() == Some("shortcuts") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "⌨️ Keyboard Shortcuts" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            table { class: "shortcuts-table",
                                tbody {
                                    tr { td { kbd { "Space" } } td { "Play / Pause" } }
                                    tr { td { kbd { "←" } " / " kbd { "→" } } td { "Seek ±5 seconds" } }
                                    tr { td { kbd { "J" } " / " kbd { "L" } } td { "Seek ±10 seconds" } }
                                    tr { td { kbd { "↑" } " / " kbd { "↓" } } td { "Volume Up / Down (up to 200%)" } }
                                    tr { td { kbd { "M" } } td { "Mute / Unmute" } }
                                    tr { td { kbd { "F" } } td { "Toggle Fullscreen" } }
                                    tr { td { kbd { "S" } } td { "Capture High-Res Screenshot" } }
                                    tr { td { kbd { "K" } } td { "Screen Lock / Unlock (Kid Lock)" } }
                                    tr { td { kbd { "N" } } td { "Night Mode Eye Comfort Filter" } }
                                    tr { td { kbd { "R" } } td { "Rotate Screen 90°" } }
                                    tr { td { kbd { "Esc" } } td { "Close Player / Close Panels" } }
                                }
                            }
                        }
                    }
                }
            }

            // File & Stream Details Modal (Frosted Glass Inspector)
            if drawer() == Some("details") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "ℹ️ Stream & File Details" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            div { style: "display: grid; grid-template-columns: 140px 1fr; gap: 14px 16px; font-size: 0.92rem; align-items: center;",
                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "File Name:" }
                                span { style: "word-break: break-all; font-weight: 700; color: #fff;", "{filename}" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Playback Source:" }
                                span {
                                    if is_local {
                                        span { class: "stream-tag-minimal", "● Direct Local Disk (0 upload, 0 latency)" }
                                    } else {
                                        span { class: "stream-tag-server", "☁️ Workspace Cloud Storage" }
                                    }
                                }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Aspect Ratio:" }
                                span { style: "color: #fff;", "📐 {aspect_ratio()}" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Decoder Mode:" }
                                span { style: "color: #fff;", "⚡ {hw_mode()} (Hardware GPU Accelerated)" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Audio Boost:" }
                                span { style: "color: #fff;", "🔊 {volume():.0}% (Web Audio GainNode)" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Lip-Sync Delay:" }
                                span { style: "color: #fff;", "⏱️ {audio_delay():.2}s Delay Offset" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Equalizer Preset:" }
                                span { style: "color: #fff;", "🎛️ {eq_preset().to_uppercase()} Active" }
                            }
                        }
                    }
                }
            }

            // File Metadata Info Modal (Photos Inspector)
            if drawer() == Some("info") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        style: "max-width: 440px;",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::InfoCircle, size: 18 }
                                span { "File Properties" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            div { style: "display: grid; grid-template-columns: 120px 1fr; gap: 10px 14px; font-size: 0.88rem;",
                                span { style: "color: rgba(255,255,255,0.65); font-weight: 600;", "Filename" }
                                span { style: "color: #fff; word-break: break-all;", "{filename}" }
                                span { style: "color: rgba(255,255,255,0.65); font-weight: 600;", "Format" }
                                span { style: "color: #60a5fa; font-weight: 700;", "{ext_badge_text}" }
                                span { style: "color: rgba(255,255,255,0.65); font-weight: 600;", "Dimensions" }
                                span { style: "color: #fff;", "{photo_dims}" }
                                span { style: "color: rgba(255,255,255,0.65); font-weight: 600;", "File Size" }
                                span { style: "color: #fff;", "{size_badge_text}" }
                                span { style: "color: rgba(255,255,255,0.65); font-weight: 600;", "Transform" }
                                span { style: "color: #fff;", "{(zoom() * 100.0).round() as i32}% • {rotation()}°" }
                            }
                        }
                    }
                }
            }

            // Playback Queue & Playlist Reorder Modal
            if drawer() == Some("queue") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal queue-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::Playlist, size: 18 }
                                span { "Playback Queue ({queue.read().len()} items)" }
                            }
                            div { style: "display: flex; align-items: center; gap: 8px;",
                                button {
                                    class: "icon-button sm",
                                    onclick: move |_| drawer.set(None),
                                    Icon { kind: IconKind::Close, size: 16 }
                                }
                            }
                        }
                        div { class: "player-drawer-body",
                            div { class: "queue-list",
                                for (idx, track_name) in queue.read().iter().enumerate() {
                                    {
                                        let is_active = track_name == &filename;
                                        let track_copy = track_name.clone();
                                        let track_display = track_name.clone();
                                        let can_move_up = idx > 0;
                                        let can_move_down = idx + 1 < queue.read().len();

                                        rsx! {
                                            div {
                                                key: "{track_name}-{idx}",
                                                class: if is_active { "queue-item is-active" } else { "queue-item" },
                                                draggable: "true",
                                                ondragstart: move |_| dragged_index.set(Some(idx)),
                                                ondragover: move |e| e.prevent_default(),
                                                ondrop: move |_| {
                                                    if let Some(from) = dragged_index() {
                                                        if from != idx {
                                                            let mut list = queue.read().clone();
                                                            let item = list.remove(from);
                                                            list.insert(idx, item);
                                                            queue.set(list);
                                                        }
                                                    }
                                                    dragged_index.set(None);
                                                },
                                                div { class: "queue-grip", title: "Drag to reorder",
                                                    Icon { kind: IconKind::Grip, size: 14 }
                                                }
                                                div { class: "queue-idx", "#{idx + 1}" }
                                                div {
                                                    class: "queue-info",
                                                    onclick: {
                                                        let t = track_copy.clone();
                                                        move |_| on_select.call(t.clone())
                                                    },
                                                    span { class: "queue-title", "{track_display}" }
                                                    if is_active {
                                                        span { class: "queue-badge-playing", "▶ NOW PLAYING" }
                                                    }
                                                }
                                                div { class: "queue-actions",
                                                    if can_move_up {
                                                        button {
                                                            class: "icon-button sm",
                                                            title: "Move Up in Queue",
                                                            onclick: move |_| {
                                                                let mut list = queue.read().clone();
                                                                list.swap(idx, idx - 1);
                                                                queue.set(list);
                                                            },
                                                            Icon { kind: IconKind::ArrowUp, size: 13 }
                                                        }
                                                    }
                                                    if can_move_down {
                                                        button {
                                                            class: "icon-button sm",
                                                            title: "Move Down in Queue",
                                                            onclick: move |_| {
                                                                let mut list = queue.read().clone();
                                                                list.swap(idx, idx + 1);
                                                                queue.set(list);
                                                            },
                                                            Icon { kind: IconKind::ArrowDown, size: 13 }
                                                        }
                                                    }
                                                    button {
                                                        class: "icon-button sm danger",
                                                        title: "Remove from Queue",
                                                        onclick: move |_| {
                                                            let mut list = queue.read().clone();
                                                            if list.len() > 1 {
                                                                list.remove(idx);
                                                                queue.set(list);
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Close, size: 13 }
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
    }
}

#[component]
fn EqBandSlider(label: &'static str, min: f64, max: f64, band_idx: usize, mut val: Signal<f64>) -> Element {
    rsx! {
        div { class: "eq-band-row",
            span { class: "eq-band-label", "{label}" }
            input {
                class: "eq-slider",
                r#type: "range",
                min: "{min}",
                max: "{max}",
                step: "0.5",
                value: "{val()}",
                oninput: move |e| {
                    if let Ok(v) = e.value().parse::<f64>() {
                        val.set(v);
                        spawn(async move {
                            let _ = document::eval(&format!(
                                "if (window.__fastmojo_player) window.__fastmojo_player.setEqBand({band_idx}, {v});"
                            ));
                        });
                    }
                },
            }
            span { class: "eq-gain-val", "{val():+0.1} dB" }
        }
    }
}

fn category_name(cat: MediaCategory) -> &'static str {
    match cat {
        MediaCategory::All => "All",
        MediaCategory::Video => "Video",
        MediaCategory::Audio => "Audio",
        MediaCategory::Image => "Image",
    }
}

fn category_rank(cat: MediaCategory) -> u8 {
    match cat {
        MediaCategory::Video => 0,
        MediaCategory::Audio => 1,
        MediaCategory::Image => 2,
        MediaCategory::All => 3,
    }
}

fn format_meta(file: &MediaFile) -> String {
    let mut parts = Vec::new();
    if let (Some(w), Some(h)) = (file.width, file.height) {
        if h >= 2160 {
            parts.push("4K UHD".to_string());
        } else if h >= 1440 {
            parts.push("2K QHD".to_string());
        } else if h >= 1080 {
            parts.push("1080p FHD".to_string());
        } else if h >= 720 {
            parts.push("720p HD".to_string());
        }
        parts.push(format!("{w}×{h}"));
    }
    if let Some(dur) = file.duration {
        parts.push(format_duration(dur));
    }
    if let Some(c) = file.codec.as_ref() {
        parts.push(c.clone());
    }
    parts.join(" • ")
}

fn format_duration(sec: f64) -> String {
    let total = sec.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn format_file_size(bytes: u64) -> String {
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
