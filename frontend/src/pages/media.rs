use dioxus::prelude::*;

use super::media_helpers::*;
use super::media_player::{extract_local_stream_id, MediaPlayerModal};
use crate::api::types::{
    LocalFolderItem, LocalMediaFolder, TransferCreateResponse, TransferFileEntry,
};
use crate::api::{use_api_client, MediaListResponse};
use crate::app::{HandoffState, Route, ThemeState, UpdateState};
use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::gesture_prefs::load_gesture_prefs;
use crate::components::icons::{Icon, IconKind};
use crate::components::js_bridge::sleep;
use crate::components::music_player::{parse_music_meta, use_music_player, MusicTrack};
use crate::components::toast::use_toast;
use crate::components::update_modal::{now_epoch_ms, stamp_last_check};
const DEFAULT_MUSIC_COVER: Asset = asset!("/assets/music_cover_default.svg");

#[derive(Clone, PartialEq, Debug)]
pub struct ActivePlayItem {
    pub name: String,
    pub url: String,
    pub is_local: bool,
    pub size: Option<u64>,
    pub modified: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub dpi: Option<u32>,
    pub bit_depth: Option<u32>,
    pub path: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LocalMediaItem {
    pub name: String,
    pub size: u64,
    pub url: String,
    pub category: MediaCategory,
    pub modified: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MediaCategory {
    All,
    Video,
    Audio,
    Image,
}

#[component]
pub fn Media() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let mut music_player = use_music_player();
    let mut theme_state = use_context::<ThemeState>();
    let mut update_state = use_context::<UpdateState>();
    let mut checking_update_hub = use_signal(|| false);
    let nav = use_navigator();

    let mut media_list = use_signal(|| MediaListResponse {
        video: vec![],
        audio: vec![],
        image: vec![],
    });
    let mut local_library = use_signal(Vec::<LocalMediaItem>::new);
    let mut device_storage = use_signal(|| None::<(u64, u64)>);
    let api_storage = api.clone();
    use_effect(move || {
        let api_s = api_storage.clone();
        spawn(async move {
            if let Ok(res) = api_s.fs_roots().await {
                let best = res
                    .roots
                    .iter()
                    .find(|r| {
                        r.id == "drive:internal"
                            || r.path == "/storage/emulated/0"
                            || r.path == "/sdcard"
                    })
                    .filter(|r| r.total_bytes.unwrap_or(0) > 0)
                    .or_else(|| {
                        res.roots
                            .iter()
                            .filter(|r| r.kind == "drive" && r.total_bytes.unwrap_or(0) > 0)
                            .max_by_key(|r| r.total_bytes.unwrap_or(0))
                    });
                if let Some(root) = best {
                    let total = root.total_bytes.unwrap_or(0);
                    let free = root.free_bytes.unwrap_or(0).min(total);
                    if total > 0 {
                        device_storage.set(Some((total.saturating_sub(free), total)));
                    }
                }
            }
        });
    });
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
    let mut remote_error = use_signal(|| None::<String>);
    let mut remote_offline = use_signal(|| false);
    let mut nas_importing = use_signal(|| None::<String>);
    let mut local_browser_open = use_signal(|| false);
    let mut local_folders = use_signal(Vec::<LocalMediaFolder>::new);
    let mut local_folders_loading = use_signal(|| false);
    let mut local_folders_supported = use_signal(|| true);
    let mut local_folders_perm_req = use_signal(|| false);
    let mut local_folders_error = use_signal(|| None::<String>);
    let mut local_active_folder = use_signal(|| None::<(String, String)>);
    let mut local_folder_items = use_signal(Vec::<LocalFolderItem>::new);
    let mut lf_timeline_mode = use_signal(|| true);
    let mut lf_category_filter = use_signal(|| None::<String>);
    let mut lf_search_open = use_signal(|| false);
    let mut lf_view_menu_open = use_signal(|| false);
    let mut lf_more_menu_open = use_signal(|| false);
    let mut lf_sort_submenu_open = use_signal(|| false);
    let mut lf_layout_mode = use_signal(|| "grid".to_string()); // "grid" | "waterfall" | "list"
    let mut lf_select_mode = use_signal(|| false);
    let mut lf_selected = use_signal(std::collections::HashSet::<String>::new);
    let mut lf_confirm_delete_sel = use_signal(|| false);
    let mut lf_sel_more_open = use_signal(|| false);
    let mut lf_album_action = use_signal(|| Option::<&'static str>::None);
    let mut lf_album_dest = use_signal(String::new);
    let mut photos_tab = use_signal(|| "photos"); // "photos" | "albums"
    let mut photos_album_filter = use_signal(|| Option::<String>::None);
    let mut lf_opened_from_home = use_signal(|| false);
    let mut lf_reopen_after_player = use_signal(|| false);
    let nav_lf = use_navigator();
    let mut gallery_viewer_items = use_signal(Vec::<LocalFolderItem>::new);
    let mut gallery_viewer_index = use_signal(|| None::<usize>);
    let mut gallery_render_limit = use_signal(|| 300usize);
    use_effect(move || {
        let _ = document::eval(
            r#"
            (function() {
                if (window.__fmaGalleryAutoLoadInstalled) return;
                window.__fmaGalleryAutoLoadInstalled = true;
                var cooling = false;
                var io = new IntersectionObserver(function(entries) {
                    if (cooling) return;
                    for (var i = 0; i < entries.length; i++) {
                        if (entries[i].isIntersecting) {
                            var btn = entries[i].target;
                            cooling = true;
                            try { btn.click(); } catch (_) {}
                            setTimeout(function() {
                                cooling = false;
                                if (btn && btn.isConnected) {
                                    var r = btn.getBoundingClientRect();
                                    if (r.top < window.innerHeight + 600) {
                                        try { btn.click(); } catch (_) {}
                                    }
                                }
                            }, 180);
                            break;
                        }
                    }
                }, { rootMargin: '600px 0px' });
                var observed = new WeakSet();
                function scan() {
                    var btns = document.querySelectorAll('[data-lf-load-more="1"]');
                    for (var j = 0; j < btns.length; j++) {
                        if (!observed.has(btns[j])) {
                            observed.add(btns[j]);
                            io.observe(btns[j]);
                        }
                    }
                }
                var mo = new MutationObserver(scan);
                if (document.body) {
                    mo.observe(document.body, { childList: true, subtree: true });
                }
                scan();
            })();
            "#,
        );
    });
    let mut gallery_touch_start_x = use_signal(|| None::<f64>);
    let mut gallery_info_open = use_signal(|| false);
    let mut photo_editor_target = use_signal(|| Option::<(String, String)>::None);
    let mut gallery_chrome_visible = use_signal(|| true);
    let mut gallery_favorites = use_signal(Vec::<String>::new);
    let gesture_prefs = use_signal(load_gesture_prefs);
    use_effect(move || {
        spawn(async move {
            let mut ev = document::eval(
                "try { dioxus.send(localStorage.getItem('fma_gallery_favs') || '[]'); } catch (_) { dioxus.send('[]'); }"
            );
            if let Ok(raw) = ev.recv::<String>().await {
                if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
                    if !list.is_empty() {
                        gallery_favorites.set(list);
                    }
                }
            }
        });
    });
    let mut local_items_loading = use_signal(|| false);
    let mut local_browser_query = use_signal(String::new);
    let initial_lf_prefs = load_lf_prefs();
    let mut local_browser_grid = use_signal(|| initial_lf_prefs.grid);
    let layout_mode = initial_lf_prefs.layout_mode.clone();
    let mut lf_prefs = use_signal(move || initial_lf_prefs.clone());
    lf_layout_mode.set(layout_mode);
    let mut lf_view_open = use_signal(|| false);
    let mut lf_draft = use_signal(load_lf_prefs);
    let mut lf_fields_open = use_signal(|| false);
    let mut lf_adv_open = use_signal(|| false);
    let mut lf_all_files = use_signal(Vec::<LocalFolderItem>::new);
    let mut lf_all_files_loading = use_signal(|| false);
    let mut media_manager_open = use_signal(|| false);
    let mut media_manager_tab = use_signal(|| "haven_t_played".to_string()); // "recent", "large", "added", "haven_t_played"
    let mut hub_menu_open = use_signal(|| false);
    let mut transfer_modal_open = use_signal(|| false);
    let mut transfer_session = use_signal(|| None::<TransferCreateResponse>);
    let mut transfer_files = use_signal(Vec::<TransferFileEntry>::new);
    let mut transfer_busy = use_signal(|| false);
    let mut networks_modal_open = use_signal(|| false);
    let mut recently_played = use_signal(load_recently_played);
    let mut error = use_signal(|| None::<String>);

    // Modals
    let mut rename_target = use_signal(|| None::<(String, bool)>); // (name, is_local)
    let mut rename_input = use_signal(String::new);
    let mut delete_target = use_signal(|| None::<(String, bool)>); // (name, is_local)
    let mut gv_delete_confirm = use_signal(|| None::<(String, String, Option<String>, String)>); // (id, name, path, kind_label)

    // Poll active Wi-Fi File Transfer session every 3s while the host modal is open
    {
        let api_tx = api.clone();
        use_effect(move || {
            if !transfer_modal_open() {
                return;
            }
            let api_tx = api_tx.clone();
            spawn(async move {
                loop {
                    sleep(3000).await;
                    if !transfer_modal_open() {
                        break;
                    }
                    let sess_opt = transfer_session.peek().clone();
                    if let Some(sess) = sess_opt {
                        if let Ok(res) = api_tx
                            .list_transfer_files(&sess.session_id, &sess.session_token)
                            .await
                        {
                            transfer_files.set(res.files);
                        }
                    }
                }
            });
        });
    }

    // Hand off any audio item opened from library, local picker, folders, or handoff to the
    // persistent global MusicPlayer (frosted card + Dynamic Island mini-player + MediaSession).
    {
        let api_audio = api.clone();
        use_effect(move || {
            let Some(item) = active_player_item.read().clone() else {
                return;
            };
            {
                let mut rec = recently_played.write();
                rec.retain(|n| n != &item.name);
                rec.insert(0, item.name.clone());
                rec.truncate(100);
                save_recently_played(&rec);
            }
            let ext = item.name.rsplit('.').next().unwrap_or("").to_lowercase();
            let is_audio =
                ["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma", "opus"].contains(&ext.as_str());
            if !is_audio {
                return;
            }
            let (artist, title) = parse_music_meta(&item.name, item.is_local);
            let clicked = MusicTrack {
                name: title,
                artist,
                url: item.url.clone(),
                is_local: item.is_local,
            };
            let mut queue: Vec<MusicTrack> = Vec::new();
            let mut seen_urls = std::collections::HashSet::<String>::new();
            let mut push_unique = |t: MusicTrack| {
                if seen_urls.insert(t.url.clone()) {
                    queue.push(t);
                }
            };
            for f in &media_list.peek().audio {
                let (a, t) = parse_music_meta(&f.name, false);
                push_unique(MusicTrack {
                    name: t,
                    artist: a,
                    url: api_audio.media_url(&f.name),
                    is_local: false,
                });
            }
            for f in local_library.peek().iter() {
                if matches!(f.category, MediaCategory::Audio) {
                    let (a, t) = parse_music_meta(&f.name, true);
                    push_unique(MusicTrack {
                        name: t,
                        artist: a,
                        url: f.url.clone(),
                        is_local: true,
                    });
                }
            }
            // Prefer active folder items when inside a folder; otherwise include all timeline audio items (`lf_all_files`).
            for f in local_folder_items
                .peek()
                .iter()
                .chain(lf_all_files.peek().iter())
            {
                if f.category == "audio" {
                    let (a, t) = parse_music_meta(&f.name, true);
                    push_unique(MusicTrack {
                        name: t,
                        artist: a,
                        url: api_audio.local_stream_url(&f.url),
                        is_local: true,
                    });
                }
            }
            if !seen_urls.contains(&clicked.url) {
                queue.insert(0, clicked.clone());
            }
            active_player_item.set(None);
            music_player.play_track(clicked, queue);
        });
    }

    // One-time delegated long-press handler for Photos / Videos / Audio tiles & rows.
    use_effect(move || {
        let _ = document::eval(
            r#"(function(){
                if (window.__fma_media_lp_bound) return;
                window.__fma_media_lp_bound = true;
                var timer = null, startX = 0, startY = 0, activeEl = null, blockNext = false;
                var SEL = '.lf-gallery-tile, .lf-audio-card, .lf-folder-row';
                function clear(){ if (timer) { clearTimeout(timer); timer = null; } activeEl = null; }
                document.addEventListener('pointerdown', function(e){
                    if (e.pointerType !== 'touch' && e.pointerType !== 'pen') return;
                    var el = e.target && e.target.closest ? e.target.closest(SEL) : null;
                    if (!el) return;
                    clear();
                    activeEl = el;
                    startX = e.clientX;
                    startY = e.clientY;
                    timer = setTimeout(function(){
                        if (!activeEl) return;
                        blockNext = true;
                        try { if (navigator.vibrate) navigator.vibrate(18); } catch(_){}
                        activeEl.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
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

    // While the Folders sheet is open and media permission is still missing, poll for the
    // grant (e.g. after the user toggles permissions in Android system settings and returns).
    let api_perm_poll = api.clone();
    use_effect(move || {
        if !local_browser_open() || !local_folders_perm_req() {
            return;
        }
        let api = api_perm_poll.clone();
        spawn(async move {
            loop {
                sleep(1200).await;
                if !local_browser_open() || !local_folders_perm_req() {
                    break;
                }
                if let Ok(res) = api.list_local_folders().await {
                    if !res.permission_required {
                        local_folders_supported.set(res.supported);
                        local_folders_perm_req.set(false);
                        local_folders.set(res.folders);
                        local_folders_error.set(None);
                        if let Some((fid, _)) = local_active_folder.peek().clone() {
                            if let Ok(items) = api.list_local_folder_items(&fid).await {
                                let mut fav_sig = gallery_favorites;
                                merge_media_store_favorites(
                                    &mut fav_sig,
                                    &items.items,
                                    items.favorite_supported,
                                );
                                local_folder_items.set(items.items);
                            }
                        }
                        break;
                    }
                }
            }
        });
    });

    // Open directly into the player when desktop app was launched with a file path ("Open with").
    let api_open_local = api.clone();
    use_effect(move || {
        let api = api_open_local.clone();
        spawn(async move {
            let mut ev = document::eval(
                "try { \
                    const params = new URLSearchParams(window.location.search); \
                    const id = params.get('open_local') || ''; \
                    if (id) { \
                        params.delete('open_local'); \
                        const next = window.location.pathname + (params.toString() ? '?' + params.toString() : '') + window.location.hash; \
                        window.history.replaceState(null, '', next); \
                    } \
                    dioxus.send(id); \
                } catch (_) { dioxus.send(''); }",
            );
            if let Ok(item_id) = ev.recv::<String>().await {
                let id = item_id.trim();
                if !id.is_empty() {
                    if let Ok(item) = api.get_local_media_item(id).await {
                        let stream_url = api.local_stream_url(&item.url);
                        active_player_item.set(Some(ActivePlayItem {
                            name: item.name,
                            url: stream_url,
                            is_local: true,
                            size: Some(item.size),
                            modified: item.modified,
                            width: item.width,
                            height: item.height,
                            dpi: None,
                            bit_depth: None,
                            path: None,
                        }));
                    }
                }
            }
        });
    });

    let mut handoff = use_context::<HandoffState>();
    let api_handoff = api.clone();
    let mut toast_handoff = toast.clone();
    use_effect(move || {
        if handoff.pending.read().open_media_manager {
            handoff.pending.write().open_media_manager = false;
            media_manager_open.set(true);
        }
        let cat_opt = handoff.pending.read().media_category.clone();
        if let Some(cat) = cat_opt {
            handoff.pending.write().media_category = None;
            let norm = cat.to_lowercase();
            match norm.as_str() {
                "image" => filter.set(MediaCategory::Image),
                "video" => filter.set(MediaCategory::Video),
                "audio" => filter.set(MediaCategory::Audio),
                _ => filter.set(MediaCategory::All),
            }
            if matches!(norm.as_str(), "image" | "video" | "audio") {
                lf_category_filter.set(Some(norm.clone()));
                lf_timeline_mode.set(true);
                lf_opened_from_home.set(true);
                local_active_folder.set(None);
                local_browser_open.set(true);
                local_folders_loading.set(true);
                lf_all_files_loading.set(true);
                let api_c = api_handoff.clone();
                spawn(async move {
                    match api_c.list_local_folders().await {
                        Ok(res) => {
                            local_folders_supported.set(res.supported);
                            local_folders_perm_req.set(res.permission_required);
                            let folder_ids: Vec<String> = res
                                .folders
                                .iter()
                                .filter(|f| {
                                    let k = f.kind.to_lowercase();
                                    if norm == "gallery" {
                                        k == "image" || k == "video"
                                    } else {
                                        k == norm
                                    }
                                })
                                .map(|f| f.id.clone())
                                .collect();
                            local_folders.set(res.folders);
                            local_folders_loading.set(false);
                            let mut all_items: Vec<LocalFolderItem> = Vec::new();
                            let mut fav_supported = false;
                            for fid in folder_ids {
                                if let Ok(resp) = api_c.list_local_folder_items(&fid).await {
                                    if resp.favorite_supported {
                                        fav_supported = true;
                                    }
                                    all_items.extend(resp.items);
                                }
                            }
                            if fav_supported {
                                let mut fav_sig = gallery_favorites;
                                merge_media_store_favorites(&mut fav_sig, &all_items, true);
                            }
                            lf_all_files.set(all_items);
                        }
                        Err(err) => {
                            local_folders_error.set(Some(err));
                            local_folders_loading.set(false);
                        }
                    }
                    lf_all_files_loading.set(false);
                });
            }
        }
        let local_id_opt = handoff.pending.read().open_local_item_id.clone();
        if let Some(lid) = local_id_opt {
            handoff.pending.write().open_local_item_id = None;
            let api_c = api_handoff.clone();
            spawn(async move {
                if let Ok(item) = api_c.get_local_media_item(&lid).await {
                    let stream_url = api_c.local_stream_url(&item.url);
                    active_player_item.set(Some(ActivePlayItem {
                        name: item.name,
                        url: stream_url,
                        is_local: true,
                        size: Some(item.size),
                        modified: item.modified,
                        width: item.width,
                        height: item.height,
                        dpi: None,
                        bit_depth: None,
                        path: None,
                    }));
                }
            });
        }
        let target_opt = handoff.pending.read().media_filename.clone();
        if let Some(fname) = target_opt {
            handoff.pending.write().media_filename = None;
            let url = api_handoff.convert_download_url(&fname);
            active_player_item.set(Some(ActivePlayItem {
                name: fname.clone(),
                url,
                is_local: false,
                size: None,
                modified: None,
                width: None,
                height: None,
                dpi: None,
                bit_depth: None,
                path: None,
            }));
            toast_handoff.success(format!("Opened converted media: {fname}"));
        }
    });

    use_effect(move || {
        let is_loading = loading();
        let _cat = *filter.read();
        let mode = view_mode();
        if !is_loading && mode == "grid" {
            spawn(async move {
                let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.staggerCards('.media-grid .media-card');");
            });
        }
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
            modified: item.modified,
            duration: None,
            width: None,
            height: None,
            codec: None,
            dpi: None,
            bit_depth: None,
            path: None,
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
            modified: f.modified,
            duration: f.duration,
            width: f.width,
            height: f.height,
            codec: f.codec.clone(),
            dpi: f.dpi,
            bit_depth: f.bit_depth,
            path: f.path.clone(),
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
            modified: f.modified,
            duration: f.duration,
            width: None,
            height: None,
            codec: None,
            dpi: None,
            bit_depth: None,
            path: f.path.clone(),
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
            modified: f.modified,
            duration: None,
            width: f.width,
            height: f.height,
            codec: None,
            dpi: f.dpi,
            bit_depth: f.bit_depth,
            path: f.path.clone(),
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
        SortBy::Name => {
            all_entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }
        SortBy::SizeDesc => all_entries.sort_by(|a, b| b.size.cmp(&a.size)),
        SortBy::Type => all_entries.sort_by_key(|e| category_rank(e.category)),
    }

    let ordered_names: Vec<String> = all_entries.iter().map(|e| e.name.clone()).collect();
    let total_count = all_entries.len();

    rsx! {
        section { class: "media-workspace",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "Media Library" }
                    p { "Stream 4K/IMAX local movies directly, customize EQ & subtitles, or browse NAS media." }
                }
                div { class: "workspace-hero-actions",
                    // Action 1: Open Local Folders Browser (Image 4) with single-file fallback
                    button {
                        class: "btn-primary",
                        r#type: "button",
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                lf_opened_from_home.set(false);
                                lf_category_filter.set(Some("gallery".to_string()));
                                lf_timeline_mode.set(true);
                                local_browser_open.set(true);
                                local_active_folder.set(None);
                                local_folder_items.set(Vec::new());
                                lf_all_files.set(Vec::new());
                                local_browser_query.set(String::new());
                                local_folders_loading.set(true);
                                lf_all_files_loading.set(true);
                                local_folders_error.set(None);
                                let api = api.clone();
                                spawn(async move {
                                    match api.list_local_folders().await {
                                        Ok(res) => {
                                            local_folders_supported.set(res.supported);
                                            local_folders_perm_req.set(res.permission_required);
                                            let folder_ids: Vec<String> = res
                                                .folders
                                                .iter()
                                                .filter(|f| {
                                                    let k = f.kind.to_lowercase();
                                                    k == "image" || k == "video"
                                                })
                                                .map(|f| f.id.clone())
                                                .collect();
                                            local_folders.set(res.folders);
                                            local_folders_loading.set(false);
                                            let mut all_items: Vec<LocalFolderItem> = Vec::new();
                                            let mut fav_supported = false;
                                            for fid in folder_ids {
                                                if let Ok(resp) = api.list_local_folder_items(&fid).await {
                                                    if resp.favorite_supported {
                                                        fav_supported = true;
                                                    }
                                                    all_items.extend(resp.items);
                                                }
                                            }
                                            if fav_supported {
                                                let mut fav_sig = gallery_favorites;
                                                merge_media_store_favorites(&mut fav_sig, &all_items, true);
                                            }
                                            lf_all_files.set(all_items);
                                        }
                                        Err(err) => {
                                            local_folders_error.set(Some(err));
                                            local_folders_loading.set(false);
                                        }
                                    }
                                    lf_all_files_loading.set(false);
                                });
                            }
                        },
                        Icon { kind: IconKind::Play, size: 16 }
                        span { "Play Local" }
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
                                        let modSec = file.lastModified ? (file.lastModified / 1000.0) : "";
                                        dioxus.send(file.name + "\n" + blobUrl + "\n" + file.size + "\n" + modSec);
                                    }
                                "#);
                                if let Ok(msg) = eval.recv::<String>().await {
                                    let mut parts = msg.splitn(4, '\n');
                                    let name = parts.next().unwrap_or("Local Media").to_string();
                                    let url = parts.next().unwrap_or("").to_string();
                                    let size = parts.next().and_then(|s| s.parse::<u64>().ok());
                                    let modified = parts.next().and_then(|s| s.parse::<f64>().ok());
                                    if !url.is_empty() {
                                        active_player_item.set(Some(ActivePlayItem {
                                            name,
                                            url,
                                            is_local: true,
                                            size,
                                            modified,
                                            width: None,
                                            height: None,
                                            dpi: None,
                                            bit_depth: None,
                                            path: None,
                                        }));
                                    }
                                }
                            });
                        },
                    }

                    // Action 2: Add multiple media files to Local Library (Instant Zero Upload)
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                let api = api.clone();
                                spawn(async move {
                                    match api.pick_files().await {
                                        Ok(resp) if resp.success => {
                                            if !resp.cancelled && !resp.items.is_empty() {
                                                let count = resp.items.len();
                                                let new_items: Vec<LocalMediaItem> = resp
                                                    .items
                                                    .into_iter()
                                                    .map(|it| {
                                                        let cat = match it.category.as_str() {
                                                            "audio" => MediaCategory::Audio,
                                                            "image" => MediaCategory::Image,
                                                            _ => MediaCategory::Video,
                                                        };
                                                        LocalMediaItem {
                                                            name: it.name,
                                                            size: it.size,
                                                            url: api.local_stream_url(&it.url),
                                                            category: cat,
                                                            modified: it.modified,
                                                        }
                                                    })
                                                    .collect();
                                                local_library.write().extend(new_items);
                                                toast.success(format!(
                                                    "Added {count} media file{} to Library (0 upload)",
                                                    if count == 1 { "" } else { "s" }
                                                ));
                                            }
                                            return;
                                        }
                                        _ => {
                                            let _ = document::eval("var el = document.getElementById('import-media-library-input'); if (el) el.click();");
                                        }
                                    }
                                });
                            }
                        },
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
                                                if (["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "opus"].includes(ext)) cat = "audio";
                                                else if (["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg"].includes(ext)) cat = "image";
                                            }
                                            let mod_sec = f.lastModified ? (f.lastModified / 1000.0) : "";
                                            lines.push(f.name + "\t" + f.size + "\t" + cat + "\t" + url + "\t" + mod_sec);
                                        }
                                        dioxus.send(lines.join("\n"));
                                    }
                                "#);
                                if let Ok(msg) = eval.recv::<String>().await {
                                    let mut new_items = Vec::new();
                                    for line in msg.lines() {
                                        let parts: Vec<&str> = line.split('\t').collect();
                                        if parts.len() >= 4 {
                                            let name = parts[0].to_string();
                                            let size = parts[1].parse::<u64>().unwrap_or(0);
                                            let cat = match parts[2] {
                                                "audio" => MediaCategory::Audio,
                                                "image" => MediaCategory::Image,
                                                _ => MediaCategory::Video,
                                            };
                                            let url = parts[3].to_string();
                                            let modified = parts.get(4).and_then(|s| s.parse::<f64>().ok());
                                            new_items.push(LocalMediaItem { name, size, url, category: cat, modified });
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
                                remote_error.set(None);
                                remote_offline.set(false);
                                let api = api.clone();
                                let path = remote_path().clone();
                                spawn(async move {
                                    match api.browse_cloud("casaos_nas", &path).await {
                                        Ok(res) => {
                                            remote_files.set(res.files);
                                            remote_offline.set(res.offline.unwrap_or(false));
                                            remote_error.set(res.error);
                                        }
                                        Err(e) => {
                                            remote_files.set(Vec::new());
                                            remote_offline.set(false);
                                            remote_error.set(Some(e));
                                        }
                                    }
                                    remote_loading.set(false);
                                });
                            }
                        },
                        Icon { kind: IconKind::Server, size: 16 }
                        span { "NAS / CasaOS" }
                    }
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        title: "Open Media Manager (storage breakdown, cleanup, recent & unplayed)",
                        onclick: move |_| media_manager_open.set(true),
                        Icon { kind: IconKind::Layers, size: 16 }
                        span { "Manager" }
                    }
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        title: "Open FastMojo Hub menu",
                        aria_label: "Open FastMojo Hub menu",
                        onclick: move |_| hub_menu_open.set(true),
                        Icon { kind: IconKind::Grid, size: 16 }
                        span { "Hub" }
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

            if let Some(nas_name) = nas_importing.read().clone() {
                div { class: "server-sync-upload-banner",
                    div { class: "sync-banner-info",
                        Icon { kind: IconKind::Download, size: 24 }
                        div { class: "sync-banner-text",
                            strong { "Importing from NAS…" }
                            p { "Downloading \"{nas_name}\" into your local media library (uploads/)…" }
                            div { class: "queue-progress-track", style: "margin-top: 6px; width: 260px;",
                                div { class: "queue-progress-fill", style: "width: 68%;" }
                            }
                        }
                    }
                }
            }

            // Workspace Library Header & Controls (Underline Tabs matching Concept A & B)
            div { class: "media-controls",
                div { class: "filter-tabs", role: "tablist",
                    FilterTab {
                        label: "All",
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
                    div { class: "search-input-wrap media-search-wrap",
                        label { class: "sr-only", r#for: "media-library-search", "Search media library" }
                        Icon { kind: IconKind::Search, size: 16, class: "search-icon".to_string() }
                        input {
                            id: "media-library-search",
                            class: "input search-input",
                            r#type: "search",
                            placeholder: "Search library…",
                            aria_label: "Search media library",
                            autocomplete: "off",
                            value: "{search}",
                            oninput: move |e| search.set(e.value()),
                        }
                        if !search.read().is_empty() {
                            button {
                                class: "search-clear-btn",
                                r#type: "button",
                                title: "Clear search",
                                aria_label: "Clear search",
                                onclick: move |_| search.set(String::new()),
                                Icon { kind: IconKind::Close, size: 14 }
                            }
                        }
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
                    div { class: "empty-panel-blueprint",
                        BlueprintGraphic { kind: BlueprintKind::MediaStream }
                    }
                    h3 { "Library is Empty" }
                    p { "Click \"Play Movie / Video\" above to play any local movie directly without uploading, or click \"Add to Local Library\" to organize your playlist." }
                }
            } else if view_mode() == "grid" {
                div { class: "media-grid",
                    for entry in all_entries.clone() {
                        {
                            let name = entry.name.clone();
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
                            let play_item_thumb = play_item_from_display(&entry);
                            let play_item_btn = play_item_thumb.clone();

                            rsx! {
                                div { key: "{name}_{is_local}", class: "media-card",
                                    div {
                                        class: "media-thumbnail",
                                        onclick: move |_| active_player_item.set(Some(play_item_thumb.clone())),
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
                                                div { class: "thumb-icon is-bg-fallback",
                                                    Icon { kind: IconKind::Media, size: 36 }
                                                }
                                                video {
                                                    src: "{media_src}#t=1.0",
                                                    preload: "metadata",
                                                    muted: true,
                                                    playsinline: true,
                                                }
                                                span { class: "badge-video", "VIDEO" }
                                            },
                                            MediaCategory::Audio => rsx! {
                                                img {
                                                    class: "media-thumb-img",
                                                    src: DEFAULT_MUSIC_COVER,
                                                    alt: "Music",
                                                    style: "width: 100%; height: 100%; object-fit: cover;",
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
                                                span { class: "server-file-tag",
                                                    Icon { kind: IconKind::Server, size: 13 }
                                                    span { " Server" }
                                                }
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
                                                onclick: move |_| active_player_item.set(Some(play_item_btn.clone())),
                                                Icon { kind: IconKind::Media, size: 14 }
                                                span { "Open" }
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
                                    let name_rename = name.clone();
                                    let name_delete = name.clone();
                                    let is_local = entry.is_local;
                                    let size_label = format_file_size(entry.size);
                                    let cat_label = category_name(entry.category);
                                    let play_item_row = play_item_from_display(&entry);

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
                                                    span { class: "server-file-tag",
                                                    Icon { kind: IconKind::Server, size: 13 }
                                                    span { " Server" }
                                                }
                                                }
                                            }
                                            td { "{cat_label}" }
                                            td { "{size_label}" }
                                            td { class: "align-right",
                                                div { class: "table-actions-row",
                                                    button {
                                                        class: "button primary sm",
                                                        onclick: move |_| active_player_item.set(Some(play_item_row.clone())),
                                                        Icon { kind: IconKind::Media, size: 14 }
                                                        span { "Open" }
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

            div { class: "media-library-footer",
                span {
                    if total_count == 1 { "Showing 1 file" } else { "Showing {total_count} files" }
                }
            }

            // Built-in VLC / MX Theatre Player Modal (video & image; audio routes to MusicPlayerOverlay)
            if let Some(item) = active_player_item.read().clone().filter(|i| {
                let ext = i.name.rsplit('.').next().unwrap_or("").to_lowercase();
                !["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma", "opus"]
                    .contains(&ext.as_str())
            }) {
                {
                    let local_video_pool: Vec<LocalFolderItem> = {
                        let folder_snap = local_folder_items.read().clone();
                        let all_snap = lf_all_files.read().clone();
                        let base = if !folder_snap.is_empty() && folder_snap.iter().any(|it| it.name == item.name) {
                            folder_snap
                        } else {
                            all_snap
                        };
                        let want_cat = if ["jpg", "jpeg", "png", "webp", "gif", "bmp", "svg", "heic"]
                            .contains(&item.name.rsplit('.').next().unwrap_or("").to_lowercase().as_str())
                        {
                            "image"
                        } else {
                            "video"
                        };
                        base.into_iter()
                            .filter(|it| it.category.eq_ignore_ascii_case(want_cat))
                            .collect()
                    };
                    let player_playlist: Vec<String> = if item.is_local && !local_video_pool.is_empty() {
                        local_video_pool.iter().map(|it| it.name.clone()).collect()
                    } else {
                        ordered_names.clone()
                    };
                    let api_sel = api.clone();
                    let all_entries_sel = all_entries.clone();
                    rsx! {
                        MediaPlayerModal {
                            item: item.clone(),
                            playlist: player_playlist,
                            on_select: move |next_name: String| {
                                if let Some(lit) = local_video_pool.iter().find(|e| e.name == next_name) {
                                    let s_url = api_sel.local_stream_url(&lit.url);
                                    active_player_item.set(Some(ActivePlayItem {
                                        name: lit.name.clone(),
                                        url: s_url,
                                        is_local: true,
                                        size: Some(lit.size),
                                        modified: lit.modified,
                                        width: lit.width,
                                        height: lit.height,
                                        dpi: None,
                                        bit_depth: None,
                                        path: lit.path.clone(),
                                    }));
                                } else if let Some(target) = all_entries_sel.iter().find(|e| e.name == next_name) {
                                    active_player_item.set(Some(play_item_from_display(target)));
                                } else {
                                    active_player_item.set(Some(ActivePlayItem {
                                        url: api_sel.media_url(&next_name),
                                        name: next_name,
                                        is_local: false,
                                        size: None,
                                        modified: None,
                                        width: None,
                                        height: None,
                                        dpi: None,
                                        bit_depth: None,
                                        path: None,
                                    }));
                                }
                            },
                    on_delete: {
                        let api = api.clone();
                        let all_entries = all_entries.clone();
                        let ordered_names = ordered_names.clone();
                        move |target_name: String| {
                            let is_local = all_entries
                                .iter()
                                .find(|e| e.name == target_name)
                                .map(|e| e.is_local)
                                .unwrap_or_else(|| {
                                    active_player_item
                                        .read()
                                        .as_ref()
                                        .map(|cur| cur.is_local)
                                        .unwrap_or(false)
                                });

                            let next_candidate = ordered_names
                                .iter()
                                .position(|n| n == &target_name)
                                .and_then(|idx| {
                                    ordered_names
                                        .get(idx + 1)
                                        .or_else(|| idx.checked_sub(1).and_then(|p| ordered_names.get(p)))
                                })
                                .cloned();

                            if is_local {
                                let local_path = active_player_item
                                    .read()
                                    .as_ref()
                                    .and_then(|cur| cur.path.clone())
                                    .filter(|p| !p.trim().is_empty())
                                    .or_else(|| {
                                        lf_all_files
                                            .read()
                                            .iter()
                                            .find(|it| it.name == target_name)
                                            .and_then(|it| it.path.clone())
                                            .filter(|p| !p.trim().is_empty())
                                    });
                                let local_id = active_player_item
                                    .read()
                                    .as_ref()
                                    .and_then(|cur| extract_local_stream_id(&cur.url))
                                    .or_else(|| {
                                        mediastore_id_for_name(
                                            &target_name,
                                            &lf_all_files.read(),
                                            &local_folder_items.read(),
                                        )
                                    });
                                if let Some(path) = local_path {
                                    let api = api.clone();
                                    let entries_snap = all_entries.clone();
                                    let del_id = local_id.clone();
                                    spawn(async move {
                                        let outcome = match api.fs_delete(&[path], true).await {
                                            Ok(_) => Ok(false),
                                            Err(err) => match del_id.clone() {
                                                Some(id) => {
                                                    fallback_trash_local_media(&api, &[id])
                                                        .await
                                                        .map_err(|_| err)
                                                }
                                                None => Err(err),
                                            },
                                        };
                                        match outcome {
                                            Ok(needs_confirm) => {
                                                if needs_confirm {
                                                    toast.info("Confirm the move to Trash in the system dialog");
                                                }
                                                local_library.write().retain(|it| it.name != target_name);
                                                lf_all_files.write().retain(|it| it.name != target_name);
                                                local_folder_items.write().retain(|it| it.name != target_name);
                                                if let Some(next_name) = next_candidate {
                                                    if let Some(target) = entries_snap.iter().find(|e| e.name == next_name) {
                                                        active_player_item.set(Some(play_item_from_display(target)));
                                                    } else {
                                                        active_player_item.set(None);
                                                    }
                                                } else {
                                                    active_player_item.set(None);
                                                }
                                            }
                                            Err(err) => toast.error(format!("Could not move to Trash: {err}")),
                                        }
                                    });
                                } else if local_id.is_some() {
                                    let api = api.clone();
                                    let entries_snap = all_entries.clone();
                                    let ids = vec![local_id.clone().unwrap_or_default()];
                                    spawn(async move {
                                        match fallback_trash_local_media(&api, &ids).await {
                                            Ok(needs_confirm) => {
                                                if needs_confirm {
                                                    toast.info("Confirm the move to Trash in the system dialog");
                                                }
                                                local_library.write().retain(|it| it.name != target_name);
                                                lf_all_files.write().retain(|it| it.name != target_name);
                                                local_folder_items.write().retain(|it| it.name != target_name);
                                                if let Some(next_name) = next_candidate {
                                                    if let Some(target) = entries_snap.iter().find(|e| e.name == next_name) {
                                                        active_player_item.set(Some(play_item_from_display(target)));
                                                    } else {
                                                        active_player_item.set(None);
                                                    }
                                                } else {
                                                    active_player_item.set(None);
                                                }
                                            }
                                            Err(err) => toast.error(format!("Could not move to Trash: {err}")),
                                        }
                                    });
                                } else {
                                    local_library.write().retain(|it| it.name != target_name);
                                    toast.success(format!("Removed {target_name} from library"));
                                    if let Some(next_name) = next_candidate {
                                        if let Some(target) = all_entries.iter().find(|e| e.name == next_name) {
                                            active_player_item.set(Some(play_item_from_display(target)));
                                        } else {
                                            active_player_item.set(None);
                                        }
                                    } else {
                                        active_player_item.set(None);
                                    }
                                }
                            } else {
                                let api = api.clone();
                                let entries_snap = all_entries.clone();
                                spawn(async move {
                                    match api.delete_media(&target_name).await {
                                        Ok(_) => {
                                            toast.success(format!("Deleted {target_name}"));
                                            if let Ok(list) = api.list_media().await {
                                                media_list.set(list);
                                            }
                                            if let Some(next_name) = next_candidate {
                                                if let Some(target) = entries_snap.iter().find(|e| e.name == next_name) {
                                                    active_player_item.set(Some(play_item_from_display(target)));
                                                } else {
                                                    active_player_item.set(None);
                                                }
                                            } else {
                                                active_player_item.set(None);
                                            }
                                        }
                                        Err(err) => toast.error(err),
                                    }
                                });
                            }
                        }
                    },
                    on_rename: {
                        let api = api.clone();
                        move |(old_n, new_n): (String, String)| {
                            let new_trimmed = new_n.trim().to_string();
                            if new_trimmed.is_empty() || new_trimmed == old_n {
                                return;
                            }
                            let is_local = active_player_item
                                .read()
                                .as_ref()
                                .map(|cur| cur.is_local)
                                .unwrap_or(false);
                            if is_local {
                                {
                                    let mut list = local_library.write();
                                    if let Some(it) = list.iter_mut().find(|x| x.name == old_n) {
                                        it.name = new_trimmed.clone();
                                    }
                                }
                                let cur_opt = active_player_item.read().clone();
                                if let Some(mut cur) = cur_opt {
                                    cur.name = new_trimmed.clone();
                                    active_player_item.set(Some(cur));
                                }
                                toast.success(format!("Renamed to {new_trimmed}"));
                            } else {
                                let api = api.clone();
                                spawn(async move {
                                    match api.rename_media(&old_n, &new_trimmed).await {
                                        Ok(_) => {
                                            toast.success(format!("Renamed to {new_trimmed}"));
                                            let cur_opt = active_player_item.read().clone();
                                            if let Some(mut cur) = cur_opt {
                                                cur.url = api.media_url(&new_trimmed);
                                                cur.name = new_trimmed.clone();
                                                if let Some(ref p) = cur.path {
                                                    if let Some(dir) = p.rsplit_once(['/', '\\']).map(|(d, _)| d) {
                                                        let sep = if p.contains('\\') { "\\" } else { "/" };
                                                        cur.path = Some(format!("{dir}{sep}{new_trimmed}"));
                                                    }
                                                }
                                                active_player_item.set(Some(cur));
                                            }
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
                    on_close: move |_| {
                        active_player_item.set(None);
                        if lf_reopen_after_player() {
                            lf_reopen_after_player.set(false);
                            local_browser_open.set(true);
                        }
                        spawn(async move {
                            let _ = document::eval("if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') { window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_orientation', mode: 'portrait' })); }").await;
                        });
                    },
                }
                }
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

            // Frosted bottom-sheet delete confirmation for Gallery / Photo Viewer
            if let Some((del_id, _del_name, del_path, del_kind)) = gv_delete_confirm.read().clone() {
                div {
                    class: "fma-del-backdrop",
                    role: "dialog",
                    aria_modal: "true",
                    onclick: move |_| gv_delete_confirm.set(None),
                    div {
                        class: "fma-del-sheet",
                        onclick: move |e| e.stop_propagation(),
                        h3 { class: "fma-del-title", "Delete this {del_kind}?" }
                        p { class: "fma-del-body",
                            "This {del_kind} will be moved from this device to \"Trash\", where you can restore it anytime or permanently delete it."
                        }
                        div { class: "fma-del-actions",
                            button {
                                class: "fma-del-btn is-cancel",
                                r#type: "button",
                                onclick: move |_| gv_delete_confirm.set(None),
                                "Cancel"
                            }
                            button {
                                class: "fma-del-btn is-delete",
                                r#type: "button",
                                onclick: {
                                    let api_del = api.clone();
                                    move |_| {
                                        gv_delete_confirm.set(None);
                                        let api_del = api_del.clone();
                                        let del_id = del_id.clone();
                                        let path_opt = del_path.clone().filter(|p| !p.trim().is_empty());
                                        if path_opt.is_some() || is_mediastore_media_id(&del_id) {
                                            spawn(async move {
                                                let outcome = if let Some(path) = path_opt {
                                                    match api_del.fs_delete(&[path], true).await {
                                                        Ok(_) => Ok(false),
                                                        Err(err) => {
                                                            if is_mediastore_media_id(&del_id) {
                                                                fallback_trash_local_media(&api_del, &[del_id.clone()])
                                                                    .await
                                                                    .map_err(|_| err)
                                                            } else {
                                                                Err(err)
                                                            }
                                                        }
                                                    }
                                                } else {
                                                    fallback_trash_local_media(&api_del, &[del_id.clone()]).await
                                                };
                                                match outcome {
                                                    Ok(needs_confirm) => {
                                                        if needs_confirm {
                                                            toast.info("Confirm the move to Trash in the system dialog");
                                                        }
                                                        let mut list = gallery_viewer_items.write();
                                                        if let Some(pos) = list.iter().position(|x| x.id == del_id) {
                                                            list.remove(pos);
                                                            if list.is_empty() {
                                                                gallery_viewer_index.set(None);
                                                            } else {
                                                                gallery_viewer_index.set(Some(pos.min(list.len() - 1)));
                                                            }
                                                        }
                                                        lf_all_files.write().retain(|x| x.id != del_id);
                                                        local_folder_items.write().retain(|x| x.id != del_id);
                                                    }
                                                    Err(e) => toast.error(format!("Could not move to Trash: {e}")),
                                                }
                                            });
                                        } else {
                                            toast.error("File path unavailable - delete from File Manager to move to Trash.");
                                        }
                                    }
                                },
                                "Delete"
                            }
                        }
                    }
                }
            }

            // Delete Modal (matches rounded frosted bottom-sheet design)
            if let Some((target_name, is_local)) = delete_target.read().clone() {
                div {
                    class: "fma-del-backdrop",
                    role: "dialog",
                    aria_modal: "true",
                    onclick: move |_| delete_target.set(None),
                    div {
                        class: "fma-del-sheet",
                        onclick: move |e| e.stop_propagation(),
                        h3 { class: "fma-del-title", "Delete this item?" }
                        p { class: "fma-del-body",
                            if is_local {
                                "This item will be moved to Trash where you can restore it anytime or permanently delete it."
                            } else {
                                "This file will be removed from your media library on this device."
                            }
                        }
                        div { class: "fma-del-actions",
                            button {
                                class: "fma-del-btn is-cancel",
                                r#type: "button",
                                onclick: move |_| delete_target.set(None),
                                "Cancel"
                            }
                            button {
                                class: "fma-del-btn is-delete",
                                r#type: "button",
                                onclick: {
                                    let target_n = target_name.clone();
                                    let api = api.clone();
                                    move |_| {
                                        if is_local {
                                            let local_path = lf_all_files
                                                .read()
                                                .iter()
                                                .find(|it| it.name == target_n)
                                                .and_then(|it| it.path.clone())
                                                .filter(|p| !p.trim().is_empty());
                                            let local_id = mediastore_id_for_name(
                                                &target_n,
                                                &lf_all_files.read(),
                                                &local_folder_items.read(),
                                            );
                                            if local_path.is_some() || local_id.is_some() {
                                                let api = api.clone();
                                                let t = target_n.clone();
                                                spawn(async move {
                                                    let outcome = if let Some(path) = local_path {
                                                        match api.fs_delete(&[path], true).await {
                                                            Ok(_) => Ok(false),
                                                            Err(err) => match local_id.clone() {
                                                                Some(id) => {
                                                                    fallback_trash_local_media(&api, &[id])
                                                                        .await
                                                                        .map_err(|_| err)
                                                                }
                                                                None => Err(err),
                                                            },
                                                        }
                                                    } else if let Some(id) = local_id.clone() {
                                                        fallback_trash_local_media(&api, &[id]).await
                                                    } else {
                                                        Err("File path unavailable - delete from File Manager to move to Trash.".to_string())
                                                    };
                                                    match outcome {
                                                        Ok(needs_confirm) => {
                                                            if needs_confirm {
                                                                toast.info("Confirm the move to Trash in the system dialog");
                                                            }
                                                            local_library.write().retain(|it| it.name != t);
                                                            lf_all_files.write().retain(|it| it.name != t);
                                                            local_folder_items.write().retain(|it| it.name != t);
                                                            delete_target.set(None);
                                                        }
                                                        Err(err) => toast.error(format!("Could not move to Trash: {err}")),
                                                    }
                                                });
                                            } else {
                                                local_library.write().retain(|it| it.name != target_n);
                                                toast.success(format!("Removed {target_n} from library"));
                                                delete_target.set(None);
                                            }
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
                                "Delete"
                            }
                        }
                    }
                }
            }

            // Image 4: Local Media Folders Browser Modal (Play Local)
            if local_browser_open() {
                {
                    let q_loc = local_browser_query.read().trim().to_lowercase();
                    let active_f = local_active_folder.read().clone();
                    let cat_f = lf_category_filter.read().clone();
                    let prefs = lf_prefs.read().clone();
                    let mut filtered_folders: Vec<LocalMediaFolder> = local_folders
                        .read()
                        .iter()
                        .filter(|f| {
                            let cat_ok = match cat_f.as_deref() {
                                Some(c) => f.kind.to_lowercase() == c,
                                None => f.kind.to_lowercase() != "document",
                            };
                            cat_ok
                                && (prefs.show_hidden || !f.name.starts_with('.'))
                                && (q_loc.is_empty() || f.name.to_lowercase().contains(&q_loc))
                        })
                        .cloned()
                        .collect();
                    sort_local_folders(&mut filtered_folders, &prefs.sort_by, prefs.ascending);
                    let show_flat_files = active_f.is_some() || prefs.view_mode == "files" || cat_f.is_some();
                    let source_items = if active_f.is_none() && show_flat_files {
                        lf_all_files.read().clone()
                    } else {
                        local_folder_items.read().clone()
                    };
                    let is_photos_cat = matches!(cat_f.as_deref(), Some("gallery") | Some("image"));
                    let active_album_f = if is_photos_cat { photos_album_filter() } else { None };
                    let mut filtered_items: Vec<LocalFolderItem> = source_items
                        .into_iter()
                        .filter(|it| {
                            let cat_ok = match cat_f.as_deref() {
                                Some("gallery") => {
                                    let k = it.category.to_lowercase();
                                    k == "image" || k == "video"
                                }
                                Some(c) => it.category.to_lowercase() == c,
                                None => true,
                            };
                            let album_ok = match active_album_f.as_deref() {
                                Some("recent") | None => true,
                                Some("camera") => {
                                    let p = it.path.as_deref().unwrap_or("").to_lowercase();
                                    p.contains("/camera/") || p.contains("\\camera\\") || p.contains("dcim/camera")
                                }
                                Some("videos") => it.category.eq_ignore_ascii_case("video"),
                                Some("screenshots") => {
                                    let p = it.path.as_deref().unwrap_or("").to_lowercase();
                                    let n = it.name.to_lowercase();
                                    p.contains("screenshot") || n.starts_with("screenshot")
                                }
                                Some("favourites") => gallery_favorites.read().iter().any(|x| x == &it.id),
                                Some(other) => {
                                    if let Some(target_folder) = other.strip_prefix("folder:") {
                                        let p = it.path.as_deref().unwrap_or("");
                                        let sep = if p.contains('\\') { '\\' } else { '/' };
                                        let parent = p
                                            .rsplit_once(sep)
                                            .map(|(d, _)| d.rsplit_once(sep).map(|(_, leaf)| leaf).unwrap_or(d))
                                            .unwrap_or("");
                                        parent.eq_ignore_ascii_case(target_folder)
                                    } else {
                                        true
                                    }
                                }
                            };
                            cat_ok
                                && album_ok
                                && (prefs.show_hidden || !it.name.starts_with('.'))
                                && (q_loc.is_empty() || it.name.to_lowercase().contains(&q_loc))
                        })
                        .collect();
                    sort_local_items(&mut filtered_items, &prefs.sort_by, prefs.ascending);
                    let api_perm = api.clone();
                    let api_add = api.clone();
                    let api_folder = api.clone();
                    let api_view_done = api.clone();

                    rsx! {
                        div {
                            class: "modal-backdrop lf-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            aria_label: "Local media folders",
                            onclick: move |_| local_browser_open.set(false),
                            div {
                                class: "lf-shell",
                                onclick: move |e| {
                                    e.stop_propagation();
                                    lf_view_menu_open.set(false);
                                    lf_more_menu_open.set(false);
                                    lf_sort_submenu_open.set(false);
                                },
                                div { class: "lf-topbar",
                                    if lf_select_mode() {
                                        button {
                                            class: "trash-pill-btn",
                                            r#type: "button",
                                            onclick: move |_| {
                                                lf_select_mode.set(false);
                                                lf_selected.write().clear();
                                            },
                                            "Cancel"
                                        }
                                        span { class: "trash-sel-count",
                                            {
                                                let sc = lf_selected.read().len();
                                                if sc == 1 { "1 selected".to_string() } else { format!("{sc} selected") }
                                            }
                                        }
                                        button {
                                            class: "trash-pill-btn",
                                            r#type: "button",
                                            onclick: {
                                                let all_ids: Vec<String> = filtered_items.iter().map(|i| i.id.clone()).collect();
                                                move |_| {
                                                    let cur_len = lf_selected.read().len();
                                                    let mut s = lf_selected.write();
                                                    if !all_ids.is_empty() && cur_len == all_ids.len() {
                                                        s.clear();
                                                    } else {
                                                        s.clear();
                                                        for id in &all_ids {
                                                            s.insert(id.clone());
                                                        }
                                                    }
                                                }
                                            },
                                            if !filtered_items.is_empty() && lf_selected.read().len() == filtered_items.len() {
                                                "Clear"
                                            } else {
                                                "Select all"
                                            }
                                        }
                                    } else {
                                        div { class: "lf-topbar-left",
                                            button {
                                                class: "docs-circle-btn",
                                                r#type: "button",
                                                aria_label: if active_f.is_some() { "Back to folders" } else { "Back" },
                                                onclick: move |_| {
                                                    if local_active_folder.read().is_some() {
                                                        local_active_folder.set(None);
                                                        local_browser_query.set(String::new());
                                                    } else {
                                                        local_browser_open.set(false);
                                                        if lf_opened_from_home() {
                                                            lf_opened_from_home.set(false);
                                                            nav_lf.replace(crate::app::Route::Home {});
                                                        }
                                                    }
                                                },
                                                Icon { kind: IconKind::ChevronLeft, size: 20 }
                                            }
                                        div { class: "docs-title-block",
                                            h2 { class: "lf-title",
                                                if let Some((_, ref fname)) = active_f {
                                                    "{fname}"
                                                } else {
                                                    match lf_category_filter().as_deref() {
                                                        Some("gallery") => "Gallery",
                                                        Some("image") => "Photos",
                                                        Some("video") => "Videos",
                                                        Some("audio") => "Audio",
                                                        _ => "Folders",
                                                    }
                                                }
                                            }
                                            span { class: "docs-subtitle",
                                                {
                                                    let n = if show_flat_files {
                                                        filtered_items.len()
                                                    } else {
                                                        filtered_folders.len()
                                                    };
                                                    format!("{n} items in total")
                                                }
                                            }
                                        }
                                    }
                                    div { class: "lf-topbar-right", style: "position: relative;",
                                        button {
                                            class: if lf_view_menu_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                                            r#type: "button",
                                            title: "View mode",
                                            aria_label: "Change view mode",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                lf_more_menu_open.set(false);
                                                lf_sort_submenu_open.set(false);
                                                lf_view_menu_open.set(!lf_view_menu_open());
                                            },
                                            match lf_layout_mode().as_str() {
                                                "list" => rsx! { Icon { kind: IconKind::List, size: 18 } },
                                                _ => rsx! { Icon { kind: IconKind::Grid, size: 18 } },
                                            }
                                        }
                                        button {
                                            class: if lf_search_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                                            r#type: "button",
                                            title: "Search",
                                            aria_label: "Toggle search",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                lf_view_menu_open.set(false);
                                                lf_more_menu_open.set(false);
                                                lf_search_open.set(!lf_search_open());
                                            },
                                            Icon { kind: IconKind::Search, size: 18 }
                                        }
                                        button {
                                            class: if lf_more_menu_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                                            r#type: "button",
                                            title: "Sort & options",
                                            aria_label: "Sort and more options",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                lf_view_menu_open.set(false);
                                                lf_sort_submenu_open.set(false);
                                                lf_more_menu_open.set(!lf_more_menu_open());
                                            },
                                            Icon { kind: IconKind::MoreVertical, size: 19 }
                                        }

                                        if lf_view_menu_open() {
                                            div {
                                                class: "lf-popover-menu",
                                                role: "menu",
                                                onclick: move |e| e.stop_propagation(),
                                                for (mode, label) in [
                                                    ("grid", "Grid view"),
                                                    ("waterfall", "Waterfall"),
                                                    ("list", "List view"),
                                                ] {
                                                    {
                                                        let active = lf_layout_mode() == mode;
                                                        let mode_s = mode.to_string();
                                                        rsx! {
                                                            button {
                                                                key: "lfvm-{mode}",
                                                                class: if active { "lf-popover-item active" } else { "lf-popover-item" },
                                                                r#type: "button",
                                                                role: "menuitemradio",
                                                                aria_checked: if active { "true" } else { "false" },
                                                                onclick: move |_| {
                                                                    let is_list = mode_s == "list";
                                                                    lf_layout_mode.set(mode_s.clone());
                                                                    lf_timeline_mode.set(!is_list);
                                                                    local_browser_grid.set(!is_list);
                                                                    let mut p = lf_prefs.read().clone();
                                                                    p.grid = !is_list;
                                                            p.layout_mode = mode_s.clone();
                                                                    save_lf_prefs(&p);
                                                                    lf_prefs.set(p);
                                                                    lf_view_menu_open.set(false);
                                                                },
                                                                span { "{label}" }
                                                                if active {
                                                                    Icon { kind: IconKind::Check, size: 16 }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        if lf_more_menu_open() {
                                            div {
                                                class: "lf-popover-menu",
                                                role: "menu",
                                                onclick: move |e| e.stop_propagation(),
                                                {
                                                    let cur_sort = lf_prefs.read().sort_by.clone();
                                                    let cur_asc = lf_prefs.read().ascending;
                                                    let sort_label = match cur_sort.as_str() {
                                                        "size" => "Size",
                                                        "name" => "Filename",
                                                        "type" => "Type",
                                                        "length" => "Length",
                                                        _ => "Date modified",
                                                    };
                                                    let dir_label = if cur_asc { "ascending" } else { "descending" };
                                                    rsx! {
                                                        button {
                                                            class: "lf-popover-item is-sort-header",
                                                            r#type: "button",
                                                            onclick: move |_| lf_sort_submenu_open.set(!lf_sort_submenu_open()),
                                                            div { class: "lf-popover-sort-meta",
                                                                span { class: "lf-popover-sort-title", "Sort" }
                                                                span { class: "lf-popover-sort-sub", "{sort_label} ({dir_label})" }
                                                            }
                                                            Icon {
                                                                kind: if lf_sort_submenu_open() { IconKind::ChevronUp } else { IconKind::ChevronDown },
                                                                size: 16,
                                                            }
                                                        }
                                                        if lf_sort_submenu_open() {
                                                            div { class: "lf-popover-divider" }
                                                            for (key, label) in [
                                                                ("date", "Date modified"),
                                                                ("size", "Size"),
                                                                ("name", "Filename"),
                                                                ("type", "Type"),
                                                            ] {
                                                                {
                                                                    let active = cur_sort == key;
                                                                    let key_s = key.to_string();
                                                                    rsx! {
                                                                        button {
                                                                            key: "lfsort-{key}",
                                                                            class: if active { "lf-popover-item active" } else { "lf-popover-item" },
                                                                            r#type: "button",
                                                                            onclick: move |_| {
                                                                                let mut p = lf_prefs.read().clone();
                                                                                if p.sort_by == key_s {
                                                                                    p.ascending = !p.ascending;
                                                                                } else {
                                                                                    p.sort_by = key_s.clone();
                                                                                    p.ascending = key_s == "name" || key_s == "type";
                                                                                }
                                                                                save_lf_prefs(&p);
                                                                                lf_prefs.set(p);
                                                                                lf_more_menu_open.set(false);
                                                                                lf_sort_submenu_open.set(false);
                                                                            },
                                                                            span { "{label}" }
                                                                            if active {
                                                                                Icon {
                                                                                    kind: if cur_asc { IconKind::ArrowUp } else { IconKind::ArrowDown },
                                                                                    size: 15,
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

                                if lf_search_open() {
                                    div { class: "lf-search-bar",
                                        label { class: "sr-only", r#for: "lf-search-input", "Filter local folders or files" }
                                        Icon { kind: IconKind::Search, size: 16 }
                                        input {
                                            id: "lf-search-input",
                                            class: "lf-search-input",
                                            r#type: "search",
                                            aria_label: "Filter local folders or files",
                                            autocomplete: "off",
                                            placeholder: if show_flat_files { "Search files…" } else { "Search folders…" },
                                            value: "{local_browser_query}",
                                            oninput: move |e| local_browser_query.set(e.value()),
                                        }
                                    }
                                }

                                div { class: "lf-body",
                                    if !show_flat_files {
                                        if local_folders_loading() {
                                            div { class: "lf-empty",
                                                p { "Scanning device folders…" }
                                            }
                                        } else if local_folders_perm_req() {
                                            div { class: "lf-empty",
                                                Icon { kind: IconKind::Folder, size: 42 }
                                                h3 { "Allow media access" }
                                                p { "Grant video and audio permission to list device folders here with zero upload." }
                                                if let Some(err) = local_folders_error.read().as_ref() {
                                                    p { class: "lf-perm-error", "{err}" }
                                                }
                                                div { class: "lf-empty-actions",
                                                    button {
                                                        class: "button primary sm",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            let api = api_perm.clone();
                                                            spawn(async move {
                                                                local_folders_loading.set(true);
                                                                local_folders_error.set(None);
                                                                if let Err(e) = api.request_local_media_permission().await {
                                                                    local_folders_error.set(Some(e));
                                                                    local_folders_loading.set(false);
                                                                    return;
                                                                }
                                                                let mut granted = false;
                                                                for _ in 0..40 {
                                                                    sleep(400).await;
                                                                    match api.list_local_folders().await {
                                                                        Ok(res) => {
                                                                            local_folders_supported.set(res.supported);
                                                                            local_folders_perm_req.set(res.permission_required);
                                                                            local_folders.set(res.folders);
                                                                            if !res.permission_required {
                                                                                local_folders_error.set(None);
                                                                                granted = true;
                                                                                break;
                                                                            }
                                                                        }
                                                                        Err(e) => {
                                                                            local_folders_error.set(Some(e));
                                                                        }
                                                                    }
                                                                }
                                                                if granted {
                                                                    if let Some((fid, _)) = local_active_folder.peek().clone() {
                                                                        if let Ok(res) = api.list_local_folder_items(&fid).await {
                                                                            let mut fav_sig = gallery_favorites;
                                                                            merge_media_store_favorites(&mut fav_sig, &res.items, res.favorite_supported);
                                                                            local_folder_items.set(res.items);
                                                                        }
                                                                    }
                                                                } else {
                                                                    local_folders_error.set(Some(
                                                                        "Media access was not granted. Allow video and audio access in system settings, then tap Refresh.".to_string(),
                                                                    ));
                                                                }
                                                                local_folders_loading.set(false);
                                                            });
                                                        },
                                                        "Allow Access"
                                                    }
                                                    button {
                                                        class: "button secondary sm",
                                                        r#type: "button",
                                                        onclick: {
                                                            let api = api.clone();
                                                            move |_| {
                                                                let api = api.clone();
                                                                spawn(async move {
                                                                    match api.pick_file().await {
                                                                        Ok(resp) if resp.success => {
                                                                            if let Some(it) = resp.item {
                                                                                let stream_url = api.local_stream_url(&it.url);
                                                                                active_player_item.set(Some(ActivePlayItem {
                                                                                    name: it.name,
                                                                                    url: stream_url,
                                                                                    is_local: true,
                                                                                    size: Some(it.size),
                                                                                    modified: it.modified,
                                                                                    width: it.width,
                                                                                    height: it.height,
                                                                                    dpi: None,
                                                                                    bit_depth: None,
                                                                                    path: None,
                                                                                }));
                                                                                local_browser_open.set(false);
                                                                            }
                                                                        }
                                                                        _ => {
                                                                            local_browser_open.set(false);
                                                                            let _ = document::eval("var el = document.getElementById('local-video-player-input'); if (el) el.click();");
                                                                        }
                                                                    }
                                                                });
                                                            }
                                                        },
                                                        "Pick Single File"
                                                    }
                                                }
                                            }
                                        } else if let Some(err) = local_folders_error.read().as_ref() {
                                            div { class: "lf-empty",
                                                Icon { kind: IconKind::Alert, size: 32 }
                                                h3 { "Could not scan folders" }
                                                p { "{err}" }
                                                button {
                                                    class: "button primary sm",
                                                    r#type: "button",
                                                    onclick: {
                                                        let api = api.clone();
                                                        move |_| {
                                                            let api = api.clone();
                                                            spawn(async move {
                                                                match api.pick_file().await {
                                                                    Ok(resp) if resp.success => {
                                                                        if let Some(it) = resp.item {
                                                                            let stream_url = api.local_stream_url(&it.url);
                                                                            active_player_item.set(Some(ActivePlayItem {
                                                                                name: it.name,
                                                                                url: stream_url,
                                                                                is_local: true,
                                                                                size: Some(it.size),
                                                                                modified: it.modified,
                                                                                width: it.width,
                                                                                height: it.height,
                                                                                dpi: None,
                                                                                bit_depth: None,
                                                                                path: None,
                                                                            }));
                                                                            local_browser_open.set(false);
                                                                        }
                                                                    }
                                                                    _ => {
                                                                        local_browser_open.set(false);
                                                                        let _ = document::eval("var el = document.getElementById('local-video-player-input'); if (el) el.click();");
                                                                    }
                                                                }
                                                            });
                                                        }
                                                    },
                                                    "Pick Single File"
                                                }
                                            }
                                        } else if !local_folders_supported() {
                                            div { class: "lf-empty",
                                                Icon { kind: IconKind::Folder, size: 42 }
                                                h3 { "Folder browser unavailable" }
                                                p { "Use the file picker to play any video, audio, or image directly with zero upload." }
                                                button {
                                                    class: "button primary sm",
                                                    r#type: "button",
                                                    onclick: {
                                                        let api = api.clone();
                                                        move |_| {
                                                            let api = api.clone();
                                                            spawn(async move {
                                                                match api.pick_file().await {
                                                                    Ok(resp) if resp.success => {
                                                                        if let Some(it) = resp.item {
                                                                            let stream_url = api.local_stream_url(&it.url);
                                                                            active_player_item.set(Some(ActivePlayItem {
                                                                                name: it.name,
                                                                                url: stream_url,
                                                                                is_local: true,
                                                                                size: Some(it.size),
                                                                                modified: it.modified,
                                                                                width: it.width,
                                                                                height: it.height,
                                                                                dpi: None,
                                                                                bit_depth: None,
                                                                                path: None,
                                                                            }));
                                                                            local_browser_open.set(false);
                                                                        }
                                                                    }
                                                                    _ => {
                                                                        local_browser_open.set(false);
                                                                        let _ = document::eval("var el = document.getElementById('local-video-player-input'); if (el) el.click();");
                                                                    }
                                                                }
                                                            });
                                                        }
                                                    },
                                                    "Browse File…"
                                                }
                                            }
                                        } else if filtered_folders.is_empty() {
                                            div { class: "lf-empty",
                                                Icon { kind: IconKind::Folder, size: 42 }
                                                h3 { "No media folders found" }
                                                p { "Add a folder or pick a single file to play directly." }
                                                div { class: "lf-empty-actions",
                                                    button {
                                                        class: "button secondary sm",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            let api = api_add.clone();
                                                            spawn(async move {
                                                                match api.pick_folder().await {
                                                                    Ok(picked) if !picked.cancelled && !picked.path.is_empty() => {
                                                                        match api.add_local_media_root(&picked.path).await {
                                                                            Ok(res) => {
                                                                                local_folders.set(res.folders);
                                                                                toast.success("Added folder to Play Local");
                                                                            }
                                                                            Err(e) => toast.error(e),
                                                                        }
                                                                    }
                                                                    Ok(_) => {}
                                                                    Err(e) => toast.error(e),
                                                                }
                                                            });
                                                        },
                                                        "Add Folder…"
                                                    }
                                                    button {
                                                        class: "button primary sm",
                                                        r#type: "button",
                                                        onclick: {
                                                            let api = api.clone();
                                                            move |_| {
                                                                let api = api.clone();
                                                                spawn(async move {
                                                                    match api.pick_file().await {
                                                                        Ok(resp) if resp.success => {
                                                                            if let Some(it) = resp.item {
                                                                                let stream_url = api.local_stream_url(&it.url);
                                                                                active_player_item.set(Some(ActivePlayItem {
                                                                                    name: it.name,
                                                                                    url: stream_url,
                                                                                    is_local: true,
                                                                                    size: Some(it.size),
                                                                                    modified: it.modified,
                                                                                    width: it.width,
                                                                                    height: it.height,
                                                                                    dpi: None,
                                                                                    bit_depth: None,
                                                                                    path: None,
                                                                                }));
                                                                                local_browser_open.set(false);
                                                                            }
                                                                        }
                                                                        _ => {
                                                                            local_browser_open.set(false);
                                                                            let _ = document::eval("var el = document.getElementById('local-video-player-input'); if (el) el.click();");
                                                                        }
                                                                    }
                                                                });
                                                            }
                                                        },
                                                        "Pick Single File"
                                                    }
                                                }
                                            }
                                        } else {
                                            div { class: if local_browser_grid() { "lf-folder-grid" } else { "lf-folder-list" },
                                                for folder in filtered_folders {
                                                    {
                                                        let fid = folder.id.clone();
                                                        let fname = folder.name.clone();
                                                        let kind_label = if folder.kind == "audio" {
                                                            if folder.count == 1 { "audio file" } else { "audio files" }
                                                        } else if folder.count == 1 {
                                                            "video"
                                                        } else {
                                                            "videos"
                                                        };
                                                        let fsize = format_file_size(folder.total_size);
                                                        let api_open = api_folder.clone();
                                                        rsx! {
                                                            button {
                                                                key: "lf-{fid}",
                                                                class: "lf-folder-row",
                                                                r#type: "button",
                                                                onclick: move |_| {
                                                                    let fid_c = fid.clone();
                                                                    let fname_c = fname.clone();
                                                                    local_active_folder.set(Some((fid_c.clone(), fname_c)));
                                                                    local_browser_query.set(String::new());
                                                                    local_items_loading.set(true);
                                                                    let api = api_open.clone();
                                                                    spawn(async move {
                                                                        match api.list_local_folder_items(&fid_c).await {
                                                                            Ok(res) => {
                                                                                let mut fav_sig = gallery_favorites;
                                                                                merge_media_store_favorites(&mut fav_sig, &res.items, res.favorite_supported);
                                                                                local_folder_items.set(res.items);
                                                                            }
                                                                            Err(e) => {
                                                                                local_folder_items.set(Vec::new());
                                                                                toast.error(e);
                                                                            }
                                                                        }
                                                                        local_items_loading.set(false);
                                                                    });
                                                                },
                                                                if prefs.show_thumb {
                                                                    div { class: "lf-folder-icon",
                                                                        Icon { kind: IconKind::Folder, size: 32 }
                                                                    }
                                                                }
                                                                div { class: "lf-folder-meta",
                                                                    span { class: "lf-folder-name", "{folder.name}" }
                                                                    div { class: "lf-folder-sub",
                                                                        span { "{folder.count} {kind_label}" }
                                                                        if prefs.show_size {
                                                                            span { class: "lf-size-pill", "{fsize}" }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    } else if (active_f.is_some() && local_items_loading()) || (active_f.is_none() && lf_all_files_loading()) {
                                        div { class: "lf-empty",
                                            crate::components::dot_loader::DotLoader { size: 58, label: "Loading files…".to_string() }
                                        }
                                    } else if is_photos_cat && active_f.is_none() && photos_tab() == "albums" {
                                        {
                                            let all_media: Vec<LocalFolderItem> = lf_all_files
                                                .read()
                                                .iter()
                                                .filter(|it| {
                                                    let k = it.category.to_lowercase();
                                                    k == "image" || k == "video"
                                                })
                                                .cloned()
                                                .collect();
                                            let favs_snap = gallery_favorites.read().clone();
                                            let recent_cov = all_media.first().map(|it| format!("/api/media/local-thumb/{}", it.id));
                                            let recent_cnt = all_media.len();

                                            let cam_items: Vec<&LocalFolderItem> = all_media
                                                .iter()
                                                .filter(|it| {
                                                    let p = it.path.as_deref().unwrap_or("").to_lowercase();
                                                    p.contains("/camera/") || p.contains("\\camera\\") || p.contains("dcim/camera")
                                                })
                                                .collect();
                                            let cam_cov = cam_items.first().map(|it| format!("/api/media/local-thumb/{}", it.id));
                                            let cam_cnt = cam_items.len();

                                            let vid_items: Vec<&LocalFolderItem> = all_media
                                                .iter()
                                                .filter(|it| it.category.eq_ignore_ascii_case("video"))
                                                .collect();
                                            let vid_cov = vid_items.first().map(|it| format!("/api/media/local-thumb/{}", it.id));
                                            let vid_cnt = vid_items.len();

                                            let ss_items: Vec<&LocalFolderItem> = all_media
                                                .iter()
                                                .filter(|it| {
                                                    let p = it.path.as_deref().unwrap_or("").to_lowercase();
                                                    let n = it.name.to_lowercase();
                                                    p.contains("screenshot") || n.starts_with("screenshot")
                                                })
                                                .collect();
                                            let ss_cov = ss_items.first().map(|it| format!("/api/media/local-thumb/{}", it.id));
                                            let ss_cnt = ss_items.len();

                                            let fav_items: Vec<&LocalFolderItem> = all_media
                                                .iter()
                                                .filter(|it| favs_snap.contains(&it.id))
                                                .collect();
                                            let fav_cov = fav_items.first().map(|it| format!("/api/media/local-thumb/{}", it.id));
                                            let fav_cnt = fav_items.len();

                                            let mut more_map: std::collections::BTreeMap<String, (usize, Option<String>)> = std::collections::BTreeMap::new();
                                            for it in &all_media {
                                                let p = it.path.as_deref().unwrap_or("");
                                                if p.is_empty() {
                                                    continue;
                                                }
                                                let sep = if p.contains('\\') { '\\' } else { '/' };
                                                let leaf = p
                                                    .rsplit_once(sep)
                                                    .map(|(d, _)| d.rsplit_once(sep).map(|(_, l)| l).unwrap_or(d))
                                                    .unwrap_or("")
                                                    .trim();
                                                if leaf.is_empty() {
                                                    continue;
                                                }
                                                let low = leaf.to_lowercase();
                                                if low == "camera" || low == "screenshots" {
                                                    continue;
                                                }
                                                let entry = more_map.entry(leaf.to_string()).or_insert_with(|| (0, Some(format!("/api/media/local-thumb/{}", it.id))));
                                                entry.0 += 1;
                                            }
                                            let mut more_albums: Vec<(String, usize, Option<String>)> = more_map
                                                .into_iter()
                                                .map(|(name, (cnt, cov))| (name, cnt, cov))
                                                .collect();
                                            more_albums.sort_by(|a, b| b.1.cmp(&a.1));

                                            let pin_cards: Vec<(&'static str, &'static str, usize, Option<String>)> = vec![
                                                ("recent", "Recent", recent_cnt, recent_cov),
                                                ("camera", "Camera", cam_cnt, cam_cov),
                                                ("videos", "Videos", vid_cnt, vid_cov),
                                                ("screenshots", "Screenshots", ss_cnt, ss_cov),
                                                ("favourites", "Favourites", fav_cnt, fav_cov),
                                            ];
                                            rsx! {
                                                div { class: "photos-albums-page",
                                                    div { class: "photos-albums-head-row",
                                                        h3 { class: "photos-albums-section-title", "Pin" }
                                                    }
                                                    div { class: "photos-albums-grid",
                                                        for (key_id, label, count, cov_opt) in pin_cards {
                                                            button {
                                                                key: "pin-{key_id}",
                                                                class: "photos-album-card",
                                                                r#type: "button",
                                                                onclick: move |_| {
                                                                    photos_album_filter.set(Some(key_id.to_string()));
                                                                    photos_tab.set("photos");
                                                                },
                                                                div { class: "photos-album-cover",
                                                                    if let Some(cov) = cov_opt {
                                                                        img {
                                                                            src: "{cov}",
                                                                            alt: "",
                                                                            loading: "lazy",
                                                                            decoding: "async",
                                                                        }
                                                                    } else {
                                                                        Icon { kind: if key_id == "videos" { IconKind::Video } else { IconKind::Image }, size: 28 }
                                                                    }
                                                                }
                                                                span { class: "photos-album-name", "{label}" }
                                                                span { class: "photos-album-count", "{count}" }
                                                            }
                                                        }
                                                    }
                                                    if !more_albums.is_empty() {
                                                        div { class: "photos-albums-head-row",
                                                            h3 { class: "photos-albums-section-title", "More albums" }
                                                        }
                                                        div { class: "photos-albums-grid",
                                                            for (name, count, cov_opt) in more_albums {
                                                                {
                                                                    let filter_key = format!("folder:{name}");
                                                                    rsx! {
                                                                        button {
                                                                            key: "malb-{name}",
                                                                            class: "photos-album-card",
                                                                            r#type: "button",
                                                                            onclick: move |_| {
                                                                                photos_album_filter.set(Some(filter_key.clone()));
                                                                                photos_tab.set("photos");
                                                                            },
                                                                            div { class: "photos-album-cover",
                                                                                if let Some(cov) = cov_opt {
                                                                                    img {
                                                                                        src: "{cov}",
                                                                                        alt: "",
                                                                                        loading: "lazy",
                                                                                        decoding: "async",
                                                                                    }
                                                                                } else {
                                                                                    Icon { kind: IconKind::Folder, size: 28 }
                                                                                }
                                                                            }
                                                                            span { class: "photos-album-name", "{name}" }
                                                                            span { class: "photos-album-count", "{count}" }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    } else if filtered_items.is_empty() {
                                        div { class: "lf-empty",
                                            Icon { kind: IconKind::Media, size: 36 }
                                            p { "No playable files match." }
                                        }
                                    } else {
                                        {
                                            let is_audio_view = lf_category_filter().as_deref() == Some("audio");
                                            let layout_now = lf_layout_mode();
                                            let searching = !q_loc.is_empty();
                                            let timeline_on = !searching && !is_audio_view && lf_timeline_mode() && prefs.sort_by == "date";
                                            if !searching && is_audio_view && layout_now != "list" {
                                                let is_waterfall = layout_now == "waterfall";
                                                let total_aud = filtered_items.len();
                                                let render_limit = gallery_render_limit();
                                                let shown_count = total_aud.min(render_limit);
                                                rsx! {
                                                    div { class: if is_waterfall { "lf-audio-grid is-waterfall" } else { "lf-audio-grid" },
                                                        for item in filtered_items.into_iter().take(render_limit) {
                                                            {
                                                                let item_name = item.name.clone();
                                                                let display_name = if prefs.show_ext {
                                                                    item.name.clone()
                                                                } else {
                                                                    strip_file_ext(&item.name).to_string()
                                                                };
                                                                let ext_badge = item
                                                                    .name
                                                                    .rsplit('.')
                                                                    .next()
                                                                    .unwrap_or("MP3")
                                                                    .to_ascii_uppercase();
                                                                let stream_url = api.local_stream_url(&item.url);
                                                                let item_size = item.size;
                                                                let size_txt = format_file_size(item.size);
                                                                let item_mod = item.modified;
                                                                let item_w = item.width;
                                                                let item_h = item.height;
                                                                let item_path = item.path.clone();
                                                                let item_id_sel = item.id.clone();
                                                                let item_id_ctx = item.id.clone();
                                                                let is_sel = lf_selected.read().contains(&item.id);
                                                                let is_lf_sel_mode = lf_select_mode();
                                                                let thumb_url = format!("/api/media/local-thumb/{}", item.id);
                                                                rsx! {
                                                                    button {
                                                                        key: "lfag-{item.id}",
                                                                        class: if is_sel { "lf-audio-card is-selected" } else { "lf-audio-card" },
                                                                        r#type: "button",
                                                                        title: "{display_name}",
                                                                        oncontextmenu: move |e| {
                                                                            e.prevent_default();
                                                                            lf_select_mode.set(true);
                                                                            lf_selected.write().insert(item_id_ctx.clone());
                                                                        },
                                                                        onclick: move |_| {
                                                                            if lf_select_mode() {
                                                                                let mut s = lf_selected.write();
                                                                                if !s.remove(&item_id_sel) {
                                                                                    s.insert(item_id_sel.clone());
                                                                                }
                                                                                return;
                                                                            }
                                                                            active_player_item.set(Some(ActivePlayItem {
                                                                                name: item_name.clone(),
                                                                                url: stream_url.clone(),
                                                                                is_local: true,
                                                                                size: Some(item_size),
                                                                                modified: item_mod,
                                                                                width: item_w,
                                                                                height: item_h,
                                                                                dpi: None,
                                                                                bit_depth: None,
                                                                                path: item_path.clone(),
                                                                            }));
                                                                        },
                                                                        div { class: "lf-audio-card-art",
                                                                            img {
                                                                                src: DEFAULT_MUSIC_COVER,
                                                                                alt: "",
                                                                                style: "position:absolute;inset:0;width:100%;height:100%;object-fit:cover;",
                                                                            }
                                                                            img {
                                                                                class: "lf-audio-cover",
                                                                                src: "{thumb_url}",
                                                                                alt: "",
                                                                                loading: "lazy",
                                                                            }
                                                                            if is_waterfall {
                                                                                span { class: "lf-audio-ext-badge", "{ext_badge}" }
                                                                            }
                                                                            if is_lf_sel_mode {
                                                                                span {
                                                                                    class: if is_sel { "trash-check is-checked" } else { "trash-check" },
                                                                                    if is_sel {
                                                                                        Icon { kind: IconKind::Check, size: 13 }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                        span { class: "lf-audio-card-title", "{display_name}" }
                                                                        span { class: "lf-audio-card-size", "{size_txt}" }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if shown_count < total_aud {
                                                        div { style: "display: flex; justify-content: center; padding: 14px 8px 20px;",
                                                            button {
                                                                class: "btn-secondary",
                                                                r#type: "button",
                                                                "data-lf-load-more": "1",
                                                                onclick: move |_| gallery_render_limit.set(gallery_render_limit() + 300),
                                                                "Loading more... ({shown_count} / {total_aud})"
                                                            }
                                                        }
                                                    }
                                                }
                                            } else if timeline_on {
                                                let now_sec = {
                                                    #[cfg(target_arch = "wasm32")]
                                                    {
                                                        js_sys::Date::now() / 1000.0
                                                    }
                                                    #[cfg(not(target_arch = "wasm32"))]
                                                    {
                                                        std::time::SystemTime::now()
                                                            .duration_since(std::time::UNIX_EPOCH)
                                                            .map(|d| d.as_secs_f64())
                                                            .unwrap_or(0.0)
                                                    }
                                                };
                                                // Respect the sort order already applied by `sort_local_items`
                                                // so Grid (timeline) and List views never flip order.
                                                let sorted_items = filtered_items;
                                                let total_sorted_len = sorted_items.len();
                                                let render_limit = gallery_render_limit();
                                                let shown_count = total_sorted_len.min(render_limit);
                                                let mut groups: Vec<(&'static str, Vec<crate::api::types::LocalFolderItem>)> = Vec::new();
                                                for item in sorted_items.into_iter().take(render_limit) {
                                                    let b = match item.modified {
                                                        Some(ts) if ts > 0.0 && now_sec >= ts => {
                                                            let age_days = (now_sec - ts) / 86400.0;
                                                            if age_days < 1.0 {
                                                                "Today"
                                                            } else if age_days < 2.0 {
                                                                "Yesterday"
                                                            } else if age_days < 7.0 {
                                                                "This Week"
                                                            } else if age_days < 30.0 {
                                                                "This Month"
                                                            } else {
                                                                "Earlier"
                                                            }
                                                        }
                                                        _ => "Earlier",
                                                    };
                                                    if let Some((last_label, ref mut vec)) = groups.last_mut() {
                                                        if *last_label == b {
                                                            vec.push(item);
                                                            continue;
                                                        }
                                                    }
                                                    groups.push((b, vec![item]));
                                                }
                                                rsx! {
                                                    div { class: "lf-gallery-wrap",
                                                        for (bucket_label, bucket_items) in groups {
                                                            section {
                                                                key: "lfg-{bucket_label}",
                                                                class: "lf-gallery-section",
                                                                div { class: "lf-gallery-header",
                                                                    span { "{bucket_label}" }
                                                                    span { class: "lf-gallery-count", "{bucket_items.len()}" }
                                                                }
                                                                div {
                                                                    class: {
                                                                        let mut cls = "lf-gallery-grid".to_string();
                                                                        if lf_category_filter().as_deref() == Some("video") {
                                                                            cls.push_str(" is-video-grid");
                                                                        }
                                                                        if lf_layout_mode() == "waterfall" {
                                                                            cls.push_str(" is-waterfall");
                                                                        }
                                                                        cls
                                                                    },
                                                                    for item in bucket_items {
                                                                        {
                                                                            let item_name = item.name.clone();
                                                                            let display_name = if prefs.show_ext {
                                                                                item.name.clone()
                                                                            } else {
                                                                                strip_file_ext(&item.name).to_string()
                                                                            };
                                                                            let stream_url = api.local_stream_url(&item.url);
                                                                            let item_size = item.size;
                                                                            let item_mod = item.modified;
                                                                            let item_w = item.width;
                                                                            let item_h = item.height;
                                                                            let item_path_g = item.path.clone();
                                                                            let dur_txt = item.duration.map(format_duration);
                                                                            let is_aud = item.category.eq_ignore_ascii_case("audio");
                                                                            let is_img = item.category.eq_ignore_ascii_case("image")
                                                                                || matches!(
                                                                                    item.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(),
                                                                                    "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "avif"
                                                                                );
                                                                            let is_vid = !is_aud && !is_img;
                                                                            let thumb_url = format!("/api/media/local-thumb/{}", item.id);
                                                                            let click_id = item.id.clone();
                                                                            let is_folder_active = active_f.is_some();
                                                                            let cat_f_click = lf_category_filter().clone();
                                                                            let item_id_sel_g = item.id.clone();
                                                                            let item_id_ctx_g = item.id.clone();
                                                                            let is_sel_g = lf_selected.read().contains(&item.id);
                                                                            let is_lf_sel_g = lf_select_mode();
                                                                            rsx! {
                                                                                button {
                                                                                    key: "lfgi-{item.id}",
                                                                                    class: if is_vid {
                                                                                        if is_sel_g { "lf-gallery-tile is-video-tile is-selected" } else { "lf-gallery-tile is-video-tile" }
                                                                                    } else if is_sel_g {
                                                                                        "lf-gallery-tile is-selected"
                                                                                    } else {
                                                                                        "lf-gallery-tile"
                                                                                    },
                                                                                    r#type: "button",
                                                                                    title: "{display_name}",
                                                                                    oncontextmenu: move |e| {
                                                                                        e.prevent_default();
                                                                                        lf_select_mode.set(true);
                                                                                        lf_selected.write().insert(item_id_ctx_g.clone());
                                                                                    },
                                                                                    onclick: move |_| {
                                                                                        if lf_select_mode() {
                                                                                            let mut s = lf_selected.write();
                                                                                            if !s.remove(&item_id_sel_g) {
                                                                                                s.insert(item_id_sel_g.clone());
                                                                                            }
                                                                                            return;
                                                                                        }
                                                                                        if is_img {
                                                                                            let src = if is_folder_active {
                                                                                                local_folder_items.read().clone()
                                                                                            } else {
                                                                                                lf_all_files.read().clone()
                                                                                            };
                                                                                            let mut ordered: Vec<LocalFolderItem> = src
                                                                                                .into_iter()
                                                                                                .filter(|it| match cat_f_click.as_deref() {
                                                                                                    Some("gallery") => it.category.eq_ignore_ascii_case("image") || it.category.eq_ignore_ascii_case("video"),
                                                                                                    Some(c) => it.category.eq_ignore_ascii_case(c),
                                                                                                    None => true,
                                                                                                })
                                                                                                .collect();
                                                                                            let p_cur = lf_prefs.read().clone();
                                                                                            sort_local_items(&mut ordered, &p_cur.sort_by, p_cur.ascending);
                                                                                            if let Some(pos) = ordered.iter().position(|x| x.id == click_id) {
                                                                                                gallery_viewer_items.set(ordered);
                                                                                                gallery_viewer_index.set(Some(pos));
                                                                                                gallery_info_open.set(false);
                                                                                                return;
                                                                                            }
                                                                                        }
                                                                                        active_player_item.set(Some(ActivePlayItem {
                                                                                            name: item_name.clone(),
                                                                                            url: stream_url.clone(),
                                                                                            is_local: true,
                                                                                            size: Some(item_size),
                                                                                            modified: item_mod,
                                                                                            width: item_w,
                                                                                            height: item_h,
                                                                                            dpi: None,
                                                                                            bit_depth: None,
                                                                                            path: item_path_g.clone(),
                                                                                        }));
                                                                                        if !is_aud {
                                                                                            lf_reopen_after_player.set(true);
                                                                                            local_browser_open.set(false);
                                                                                        }
                                                                                    },
                                                                                    if is_img {
                                                                                        img {
                                                                                            class: "lf-gallery-media",
                                                                                            src: "{thumb_url}",
                                                                                            alt: "",
                                                                                            loading: "lazy",
                                                                                        }
                                                                                    } else if is_vid {
                                                                                        img {
                                                                                            class: "lf-gallery-media",
                                                                                            src: "{thumb_url}",
                                                                                            alt: "",
                                                                                            loading: "lazy",
                                                                                        }
                                                                                        span { class: "lf-gallery-play-badge",
                                                                                            Icon { kind: IconKind::Play, size: 18 }
                                                                                        }
                                                                                        if let Some(ref d) = dur_txt {
                                                                                            span { class: "lf-gallery-dur", "{d}" }
                                                                                        }
                                                                                        span { class: "lf-gallery-tile-title", "{display_name}" }
                                                                                    } else {
                                                                                        div { class: "lf-gallery-audio-tile",
                                                                                            img {
                                                                                                src: DEFAULT_MUSIC_COVER,
                                                                                                alt: "",
                                                                                                style: "position:absolute;inset:0;width:100%;height:100%;object-fit:cover;",
                                                                                            }
                                                                                            img {
                                                                                                class: "lf-audio-cover",
                                                                                                src: "{thumb_url}",
                                                                                                alt: "",
                                                                                                loading: "lazy",
                                                                                            }
                                                                                            span { class: "lf-gallery-audio-name", "{display_name}" }
                                                                                        }
                                                                                    }
                                                                                    if is_lf_sel_g {
                                                                                        span {
                                                                                            class: if is_sel_g { "trash-check is-checked" } else { "trash-check" },
                                                                                            if is_sel_g {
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
                                                        }
                                                        if shown_count < total_sorted_len {
                                                            div { style: "display: flex; justify-content: center; padding: 14px 8px 20px;",
                                                                button {
                                                                    class: "btn-secondary",
                                                                    r#type: "button",
                                                                    "data-lf-load-more": "1",
                                                                    onclick: move |_| gallery_render_limit.set(gallery_render_limit() + 300),
                                                                    "Loading more... ({shown_count} / {total_sorted_len})"
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            } else {
                                                rsx! {
                                                    div { class: if local_browser_grid() && !searching { "lf-folder-grid" } else { "lf-folder-list" },
                                                        for item in filtered_items {
                                                            {
                                                                let item_name = item.name.clone();
                                                                let display_name = if prefs.show_ext {
                                                                    item.name.clone()
                                                                } else {
                                                                    strip_file_ext(&item.name).to_string()
                                                                };
                                                                let stream_url = api.local_stream_url(&item.url);
                                                                let item_size = item.size;
                                                                let item_mod = item.modified;
                                                                let item_w = item.width;
                                                                let item_h = item.height;
                                                                let item_path_l = item.path.clone();
                                                                let size_txt = format_file_size(item.size);
                                                                let dur_txt = item.duration.map(format_duration);
                                                                let res_txt = match (item.width, item.height) {
                                                                    (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{w}×{h}")),
                                                                    _ => None,
                                                                };
                                                                let date_txt = item.modified.map(format_epoch_date);
                                                                let is_aud = item.category.eq_ignore_ascii_case("audio");
                                                                let is_img_l = item.category.eq_ignore_ascii_case("image")
                                                                    || matches!(
                                                                        item.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(),
                                                                        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "avif"
                                                                    );
                                                                let click_id_l = item.id.clone();
                                                                let item_id_sel_l = item.id.clone();
                                                                let item_id_ctx_l = item.id.clone();
                                                                let is_sel_l = lf_selected.read().contains(&item.id);
                                                                let is_lf_sel_l = lf_select_mode();
                                                                let is_folder_active_l = active_f.is_some();
                                                                let cat_f_click_l = lf_category_filter().clone();
                                                                rsx! {
                                                                    button {
                                                                        key: "lfi-{item.id}",
                                                                        class: if is_sel_l { "lf-folder-row is-selected" } else { "lf-folder-row" },
                                                                        r#type: "button",
                                                                        oncontextmenu: move |e| {
                                                                            e.prevent_default();
                                                                            lf_select_mode.set(true);
                                                                            lf_selected.write().insert(item_id_ctx_l.clone());
                                                                        },
                                                                        onclick: move |_| {
                                                                            if lf_select_mode() {
                                                                                let mut s = lf_selected.write();
                                                                                if !s.remove(&item_id_sel_l) {
                                                                                    s.insert(item_id_sel_l.clone());
                                                                                }
                                                                                return;
                                                                            }
                                                                            if is_img_l {
                                                                                let src = if is_folder_active_l {
                                                                                    local_folder_items.read().clone()
                                                                                } else {
                                                                                    lf_all_files.read().clone()
                                                                                };
                                                                                let ordered: Vec<LocalFolderItem> = src
                                                                                    .into_iter()
                                                                                    .filter(|it| match cat_f_click_l.as_deref() {
                                                                                        Some("gallery") => it.category.eq_ignore_ascii_case("image") || it.category.eq_ignore_ascii_case("video"),
                                                                                        Some(c) => it.category.eq_ignore_ascii_case(c),
                                                                                        None => true,
                                                                                    })
                                                                                    .collect();
                                                                                if let Some(pos) = ordered.iter().position(|x| x.id == click_id_l) {
                                                                                    gallery_viewer_items.set(ordered);
                                                                                    gallery_viewer_index.set(Some(pos));
                                                                                    gallery_info_open.set(false);
                                                                                    return;
                                                                                }
                                                                            }
                                                                            active_player_item.set(Some(ActivePlayItem {
                                                                                name: item_name.clone(),
                                                                                url: stream_url.clone(),
                                                                                is_local: true,
                                                                                size: Some(item_size),
                                                                                modified: item_mod,
                                                                                width: item_w,
                                                                                height: item_h,
                                                                                dpi: None,
                                                                                bit_depth: None,
                                                                                path: item_path_l.clone(),
                                                                            }));
                                                                            if !is_aud {
                                                                                lf_reopen_after_player.set(true);
                                                                                local_browser_open.set(false);
                                                                            }
                                                                        },
                                                                        if prefs.show_thumb {
                                                                            div { class: "lf-folder-icon lf-file-icon lf-audio-icon-wrap",
                                                                                if is_aud {
                                                                                    img {
                                                                                        src: DEFAULT_MUSIC_COVER,
                                                                                        alt: "",
                                                                                        style: "position:absolute;inset:0;width:100%;height:100%;object-fit:cover;border-radius:inherit;",
                                                                                    }
                                                                                    img {
                                                                                        class: "lf-audio-cover",
                                                                                        src: "/api/media/local-thumb/{item.id}",
                                                                                        alt: "",
                                                                                        loading: "lazy",
                                                                                    }
                                                                                } else {
                                                                                    Icon { kind: IconKind::Video, size: 26 }
                                                                                }
                                                                                if prefs.length_on_thumb {
                                                                                    if let Some(ref d) = dur_txt {
                                                                                        span { class: "lf-dur-overlay", "{d}" }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                        div { class: "lf-folder-meta",
                                                                            span { class: "lf-folder-name", "{display_name}" }
                                                                            div { class: "lf-folder-sub",
                                                                                if prefs.show_length && !prefs.length_on_thumb {
                                                                                    if let Some(d) = dur_txt {
                                                                                        span { "{d}" }
                                                                                    }
                                                                                }
                                                                                if prefs.show_resolution {
                                                                                    if let Some(r) = res_txt {
                                                                                        span { "{r}" }
                                                                                    }
                                                                                }
                                                                                if prefs.show_size {
                                                                                    span { class: "lf-size-pill", "{size_txt}" }
                                                                                }
                                                                                if prefs.show_date {
                                                                                    if let Some(dt) = date_txt {
                                                                                        span { "{dt}" }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                        if is_lf_sel_l {
                                                                            span {
                                                                                class: if is_sel_l { "fs-row-check is-checked" } else { "fs-row-check" },
                                                                                if is_sel_l {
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
                                            }
                                        }
                                    }
                                }

                                // Floating frosted Photos | Albums | Create bottom nav pill
                                if is_photos_cat && active_f.is_none() && !lf_select_mode() && gallery_viewer_index().is_none() {
                                    div { class: "photos-bottom-nav-wrap",
                                        div { class: "photos-bottom-nav-pill",
                                            button {
                                                class: if photos_tab() == "photos" { "photos-nav-btn is-active" } else { "photos-nav-btn" },
                                                r#type: "button",
                                                onclick: move |_| {
                                                    photos_album_filter.set(None);
                                                    photos_tab.set("photos");
                                                },
                                                Icon { kind: IconKind::Image, size: 20 }
                                                span { "Photos" }
                                            }
                                            button {
                                                class: if photos_tab() == "albums" { "photos-nav-btn is-active" } else { "photos-nav-btn" },
                                                r#type: "button",
                                                onclick: move |_| photos_tab.set("albums"),
                                                Icon { kind: IconKind::Folder, size: 20 }
                                                span { "Albums" }
                                            }
                                            button {
                                                class: "photos-nav-btn",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    nav_lf.push(Route::Convert {});
                                                },
                                                Icon { kind: IconKind::Edit, size: 20 }
                                                span { "Create" }
                                            }
                                        }
                                    }
                                }

                                // Floating bottom frosted 5-button action pill for Photos / Videos / Audio multi-select
                                if lf_select_mode() && !lf_selected.read().is_empty() {
                                    {
                                        let all_fav = {
                                            let favs = gallery_favorites.read();
                                            let sel = lf_selected.read();
                                            !sel.is_empty() && sel.iter().all(|id| favs.contains(id))
                                        };
                                        let api_fav_multi = api.clone();
                                        rsx! {
                                            div { class: "trash-float-wrap media-sel-float-wrap",
                                                if lf_sel_more_open() {
                                                    div {
                                                        class: "media-sel-more-backdrop",
                                                        onclick: move |_| lf_sel_more_open.set(false),
                                                    }
                                                    div {
                                                        class: "media-sel-more-menu",
                                                        role: "menu",
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                lf_sel_more_open.set(false);
                                                                lf_album_dest.set(String::new());
                                                                lf_album_action.set(Some("move"));
                                                            },
                                                            "Move to album"
                                                        }
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                lf_sel_more_open.set(false);
                                                                lf_album_dest.set(String::new());
                                                                lf_album_action.set(Some("copy"));
                                                            },
                                                            "Copy to album"
                                                        }
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                lf_sel_more_open.set(false);
                                                                toast.info("Android MediaStore locks date & time edits — use desktop EXIF tools or Convert.");
                                                            },
                                                            "Adjust date & time"
                                                        }
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                lf_sel_more_open.set(false);
                                                                lf_select_mode.set(false);
                                                                lf_selected.write().clear();
                                                                toast.info("Open Format Converter to create a GIF.");
                                                                nav_lf.push(Route::Convert {});
                                                            },
                                                            "Create GIF"
                                                        }
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                lf_sel_more_open.set(false);
                                                                lf_select_mode.set(false);
                                                                lf_selected.write().clear();
                                                                toast.info("Use Scan & Image → PDF inside File & PDF Studio.");
                                                                nav_lf.push(Route::Convert {});
                                                            },
                                                            "Convert to PDF"
                                                        }
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                lf_sel_more_open.set(false);
                                                                let mut handoff_c = handoff.clone();
                                                                let sel_ids = lf_selected.read().clone();
                                                                let img_paths: Vec<String> = lf_all_files
                                                                    .read()
                                                                    .iter()
                                                                    .chain(local_folder_items.read().iter())
                                                                    .filter(|it| sel_ids.contains(&it.id))
                                                                    .filter(|it| {
                                                                        let ext = it.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                                                                        matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "heic" | "heif")
                                                                    })
                                                                    .filter_map(|it| it.path.clone())
                                                                    .filter(|p| !p.trim().is_empty())
                                                                    .collect();
                                                                if img_paths.is_empty() {
                                                                    toast.error("Select at least one image (JPG, PNG, WebP, HEIC) to compress.");
                                                                    return;
                                                                }
                                                                handoff_c.pending.set(crate::app::PendingHandoff {
                                                                    compress_paths: Some(img_paths.clone()),
                                                                    ..Default::default()
                                                                });
                                                                toast.info(format!("Compressing {} image(s)…", img_paths.len()));
                                                                nav_lf.push(Route::Compress {});
                                                            },
                                                            Icon { kind: IconKind::Compress, size: 16 }
                                                            span { "Compress" }
                                                        }
                                                        button {
                                                            class: "media-sel-more-item",
                                                            r#type: "button",
                                                            onclick: {
                                                                let api_priv = api.clone();
                                                                move |_| {
                                                                    lf_sel_more_open.set(false);
                                                                    let sel_ids = lf_selected.read().clone();
                                                                    let paths: Vec<String> = lf_all_files
                                                                        .read()
                                                                        .iter()
                                                                        .chain(local_folder_items.read().iter())
                                                                        .filter(|it| sel_ids.contains(&it.id))
                                                                        .filter_map(|it| it.path.clone())
                                                                        .filter(|p| !p.trim().is_empty())
                                                                        .collect();
                                                                    let Some(first) = paths.first().cloned() else {
                                                                        toast.error("File paths unavailable — manage privacy from File Manager.");
                                                                        return;
                                                                    };
                                                                    let sep = if first.contains('\\') { '\\' } else { '/' };
                                                                    let parent = first.rsplit_once(sep).map(|(d, _)| d.to_string()).unwrap_or_default();
                                                                    if parent.is_empty() {
                                                                        toast.error("Could not resolve parent folder.");
                                                                        return;
                                                                    }
                                                                    let priv_dir = format!("{parent}{sep}.FastMojoPrivate");
                                                                    let mut uniq = Vec::new();
                                                                    let mut seen = std::collections::HashSet::new();
                                                                    for p in paths {
                                                                        if seen.insert(p.clone()) {
                                                                            uniq.push(p);
                                                                        }
                                                                    }
                                                                    let api_priv = api_priv.clone();
                                                                    spawn(async move {
                                                                        let _ = api_priv.fs_mkdir(&parent, ".FastMojoPrivate").await;
                                                                        match api_priv.fs_move(&uniq, &priv_dir).await {
                                                                            Ok(_) => {
                                                                                lf_all_files.write().retain(|it| !sel_ids.contains(&it.id));
                                                                                local_folder_items.write().retain(|it| !sel_ids.contains(&it.id));
                                                                                lf_selected.write().clear();
                                                                                lf_select_mode.set(false);
                                                                                toast.success(format!("Moved {} item(s) to .FastMojoPrivate", uniq.len()));
                                                                            }
                                                                            Err(e) => toast.error(format!("Could not set private: {e}")),
                                                                        }
                                                                    });
                                                                }
                                                            },
                                                            "Set as private"
                                                        }
                                                    }
                                                }
                                                div { class: "trash-float-pill media-sel-float-pill",
                                                    // 1. Share
                                                    button {
                                                        class: "media-sel-bar-btn",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            lf_sel_more_open.set(false);
                                                            let sel_ids = lf_selected.read().clone();
                                                            let items: Vec<(String, String)> = lf_all_files
                                                                .read()
                                                                .iter()
                                                                .chain(local_folder_items.read().iter())
                                                                .filter(|it| sel_ids.contains(&it.id))
                                                                .map(|it| (it.id.clone(), it.name.clone()))
                                                                .collect();
                                                            if let Some((first_id, first_name)) = items.first().cloned() {
                                                                if items.len() == 1 {
                                                                    let id_j = serde_json::to_string(&first_id).unwrap_or_else(|_| "\"\"".to_string());
                                                                    let name_j = serde_json::to_string(&first_name).unwrap_or_else(|_| "\"\"".to_string());
                                                                    let _ = document::eval(&format!(
                                                                        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'share_media', itemId: {id_j} }})); }} else if (navigator.share) {{ navigator.share({{ title: {name_j} }}).catch(()=>{{}}); }}"
                                                                    ));
                                                                } else {
                                                                    let names = items.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ");
                                                                    let txt_j = serde_json::to_string(&names).unwrap_or_else(|_| "\"\"".to_string());
                                                                    let _ = document::eval(&format!(
                                                                        "if (navigator.share) {{ navigator.share({{ title: '{} items', text: {txt_j} }}).catch(()=>{{}}); }} else if (navigator.clipboard) {{ navigator.clipboard.writeText({txt_j}).catch(()=>{{}}); }}",
                                                                        items.len()
                                                                    ));
                                                                    toast.info(format!("Sharing {} selected item(s)", items.len()));
                                                                }
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Share, size: 19 }
                                                        span { "Share" }
                                                    }
                                                    // 2. Favourite
                                                    button {
                                                        class: if all_fav { "media-sel-bar-btn is-active" } else { "media-sel-bar-btn" },
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            lf_sel_more_open.set(false);
                                                            let sel_ids = lf_selected.read().clone();
                                                            let now_fav = {
                                                                let mut favs = gallery_favorites.write();
                                                                let remove_all = !sel_ids.is_empty() && sel_ids.iter().all(|id| favs.contains(id));
                                                                if remove_all {
                                                                    favs.retain(|id| !sel_ids.contains(id));
                                                                } else {
                                                                    for id in &sel_ids {
                                                                        if !favs.contains(id) {
                                                                            favs.push(id.clone());
                                                                        }
                                                                    }
                                                                }
                                                                persist_gallery_favorites(&favs);
                                                                !remove_all
                                                            };
                                                            if now_fav {
                                                                toast.success(format!("Added {} item(s) to Favourites", sel_ids.len()));
                                                            } else {
                                                                toast.info(format!("Removed {} item(s) from Favourites", sel_ids.len()));
                                                            }
                                                            let sel_ids_vec: Vec<String> = sel_ids.iter().cloned().collect();
                                                            sync_favorites_to_device(&api_fav_multi, &sel_ids_vec, now_fav);
                                                        },
                                                        svg {
                                                            width: "19",
                                                            height: "19",
                                                            view_box: "0 0 24 24",
                                                            fill: if all_fav { "currentColor" } else { "none" },
                                                            stroke: "currentColor",
                                                            stroke_width: "1.8",
                                                            stroke_linecap: "round",
                                                            stroke_linejoin: "round",
                                                            path { d: "M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z" }
                                                        }
                                                        span { "Favourite" }
                                                    }
                                                    // 3. Create
                                                    button {
                                                        class: "media-sel-bar-btn",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            lf_sel_more_open.set(false);
                                                            lf_select_mode.set(false);
                                                            lf_selected.write().clear();
                                                            nav_lf.push(Route::Convert {});
                                                        },
                                                        Icon { kind: IconKind::Edit, size: 19 }
                                                        span { "Create" }
                                                    }
                                                    // 4. Delete (moves to Trash — never "Delete all")
                                                    button {
                                                        class: "media-sel-bar-btn is-danger",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            lf_sel_more_open.set(false);
                                                            lf_confirm_delete_sel.set(true);
                                                        },
                                                        Icon { kind: IconKind::Trash, size: 19 }
                                                        span { "Delete" }
                                                    }
                                                    // 5. More (⋮)
                                                    button {
                                                        class: if lf_sel_more_open() { "media-sel-bar-btn is-active" } else { "media-sel-bar-btn" },
                                                        r#type: "button",
                                                        aria_label: "More options",
                                                        onclick: move |_| {
                                                            let cur = *lf_sel_more_open.peek();
                                                            lf_sel_more_open.set(!cur);
                                                        },
                                                        Icon { kind: IconKind::MoreVertical, size: 19 }
                                                        span { "More" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                // Move / Copy to album modal
                                if let Some(action_kind) = lf_album_action() {
                                    {
                                        let is_move = action_kind == "move";
                                        let mut album_dirs: Vec<String> = Vec::new();
                                        let mut seen_dirs = std::collections::HashSet::new();
                                        for it in lf_all_files.read().iter().chain(local_folder_items.read().iter()) {
                                            if let Some(ref p) = it.path {
                                                let sep = if p.contains('\\') { '\\' } else { '/' };
                                                if let Some((d, _)) = p.rsplit_once(sep) {
                                                    if !d.is_empty() && seen_dirs.insert(d.to_string()) {
                                                        album_dirs.push(d.to_string());
                                                        if album_dirs.len() >= 10 {
                                                            break;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        let dest_val = lf_album_dest();
                                        rsx! {
                                            div {
                                                class: "fma-del-backdrop",
                                                role: "dialog",
                                                aria_modal: "true",
                                                onclick: move |_| lf_album_action.set(None),
                                                div {
                                                    class: "fma-del-sheet media-album-sheet",
                                                    onclick: move |e| e.stop_propagation(),
                                                    h3 { class: "fma-del-title",
                                                        if is_move { "Move to album" } else { "Copy to album" }
                                                    }
                                                    input {
                                                        class: "media-album-input",
                                                        r#type: "text",
                                                        placeholder: "Enter destination folder path…",
                                                        value: "{dest_val}",
                                                        oninput: move |e| lf_album_dest.set(e.value()),
                                                    }
                                                    if !album_dirs.is_empty() {
                                                        div { class: "media-album-chips",
                                                            for d in album_dirs {
                                                                {
                                                                    let d_set = d.clone();
                                                                    let label = d.rsplit(&['/', '\\'][..]).next().unwrap_or(&d).to_string();
                                                                    rsx! {
                                                                        button {
                                                                            key: "alb-{d}",
                                                                            class: "media-album-chip",
                                                                            r#type: "button",
                                                                            title: "{d}",
                                                                            onclick: move |_| lf_album_dest.set(d_set.clone()),
                                                                            "{label}"
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                    div { class: "fma-del-actions",
                                                        button {
                                                            class: "fma-del-btn is-cancel",
                                                            r#type: "button",
                                                            onclick: move |_| lf_album_action.set(None),
                                                            "Cancel"
                                                        }
                                                        button {
                                                            class: "fma-del-btn media-album-confirm",
                                                            r#type: "button",
                                                            onclick: {
                                                                let api_alb = api.clone();
                                                                move |_| {
                                                                    let dest = lf_album_dest().trim().to_string();
                                                                    if dest.is_empty() {
                                                                        toast.error("Pick or enter a destination album folder.");
                                                                        return;
                                                                    }
                                                                    let sel_ids = lf_selected.read().clone();
                                                                    let mut uniq = Vec::new();
                                                                    let mut seen = std::collections::HashSet::new();
                                                                    for it in lf_all_files.read().iter().chain(local_folder_items.read().iter()) {
                                                                        if sel_ids.contains(&it.id) {
                                                                            if let Some(ref p) = it.path {
                                                                                if !p.trim().is_empty() && seen.insert(p.clone()) {
                                                                                    uniq.push(p.clone());
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                    if uniq.is_empty() {
                                                                        toast.error("File paths unavailable — use File Manager.");
                                                                        return;
                                                                    }
                                                                    lf_album_action.set(None);
                                                                    let api_alb = api_alb.clone();
                                                                    spawn(async move {
                                                                        let res = if is_move {
                                                                            api_alb.fs_move(&uniq, &dest).await
                                                                        } else {
                                                                            api_alb.fs_copy(&uniq, &dest).await
                                                                        };
                                                                        match res {
                                                                            Ok(_) => {
                                                                                if is_move {
                                                                                    lf_all_files.write().retain(|it| !sel_ids.contains(&it.id));
                                                                                    local_folder_items.write().retain(|it| !sel_ids.contains(&it.id));
                                                                                    toast.success(format!("Moved {} item(s)", uniq.len()));
                                                                                } else {
                                                                                    toast.success(format!("Copied {} item(s)", uniq.len()));
                                                                                }
                                                                                lf_selected.write().clear();
                                                                                lf_select_mode.set(false);
                                                                            }
                                                                            Err(e) => toast.error(format!("Album action failed: {e}")),
                                                                        }
                                                                    });
                                                                }
                                                            },
                                                            if is_move { "Move" } else { "Copy" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                if lf_confirm_delete_sel() {
                                    div {
                                        class: "fma-del-backdrop",
                                        role: "dialog",
                                        aria_modal: "true",
                                        onclick: move |_| lf_confirm_delete_sel.set(false),
                                        div {
                                            class: "fma-del-sheet",
                                            onclick: move |e| e.stop_propagation(),
                                            h3 { class: "fma-del-title",
                                                "Delete {lf_selected.read().len()} item(s)?"
                                            }
                                            p { class: "fma-del-body",
                                                "Selected items will be moved to \"Trash\", where you can restore them anytime or permanently delete them."
                                            }
                                            div { class: "fma-del-actions",
                                                button {
                                                    class: "fma-del-btn is-cancel",
                                                    r#type: "button",
                                                    onclick: move |_| lf_confirm_delete_sel.set(false),
                                                    "Cancel"
                                                }
                                                button {
                                                    class: "fma-del-btn is-delete",
                                                    r#type: "button",
                                                    onclick: {
                                                        let api_del = api.clone();
                                                        move |_| {
                                                            lf_confirm_delete_sel.set(false);
                                                            let sel_ids = lf_selected.read().clone();
                                                            let paths: Vec<String> = lf_all_files
                                                                .read()
                                                                .iter()
                                                                .chain(local_folder_items.read().iter())
                                                                .filter(|it| sel_ids.contains(&it.id))
                                                                .filter_map(|it| it.path.clone())
                                                                .filter(|p| !p.trim().is_empty())
                                                                .collect();
                                                            let mut uniq_paths = Vec::new();
                                                            let mut seen = std::collections::HashSet::new();
                                                            for p in paths {
                                                                if seen.insert(p.clone()) {
                                                                    uniq_paths.push(p);
                                                                }
                                                            }
                                                            let fallback_ids: Vec<String> = sel_ids
                                                                .iter()
                                                                .filter(|id| is_mediastore_media_id(id))
                                                                .cloned()
                                                                .collect();
                                                            if uniq_paths.is_empty() && fallback_ids.is_empty() {
                                                                toast.error("File paths unavailable - delete from File Manager.");
                                                                return;
                                                            }
                                                            let api_del = api_del.clone();
                                                            spawn(async move {
                                                                let outcome = if !uniq_paths.is_empty() {
                                                                    match api_del.fs_delete(&uniq_paths, true).await {
                                                                        Ok(_) => Ok(false),
                                                                        Err(err) => {
                                                                            if fallback_ids.is_empty() {
                                                                                Err(err)
                                                                            } else {
                                                                                fallback_trash_local_media(&api_del, &fallback_ids)
                                                                                    .await
                                                                                    .map_err(|_| err)
                                                                            }
                                                                        }
                                                                    }
                                                                } else {
                                                                    fallback_trash_local_media(&api_del, &fallback_ids).await
                                                                };
                                                                match outcome {
                                                                    Ok(needs_confirm) => {
                                                                        if needs_confirm {
                                                                            toast.info("Confirm the move to Trash in the system dialog");
                                                                        }
                                                                        lf_all_files.write().retain(|it| !sel_ids.contains(&it.id));
                                                                        local_folder_items.write().retain(|it| !sel_ids.contains(&it.id));
                                                                        lf_selected.write().clear();
                                                                        lf_select_mode.set(false);
                                                                    }
                                                                    Err(e) => toast.error(format!("Could not move to Trash: {e}")),
                                                                }
                                                            });
                                                        }
                                                    },
                                                    "Delete"
                                                }
                                            }
                                        }
                                    }
                                }

                                // Full-screen swipeable Gallery Lightbox Viewer (images, GIFs, videos)
                                if let Some(v_idx) = gallery_viewer_index() {
                                    {
                                        let v_items = gallery_viewer_items.read().clone();
                                        if let Some(cur) = v_items.get(v_idx).cloned() {
                                            let total_v = v_items.len();
                                            let is_cur_vid = cur.category == "video";
                                            let cur_stream = api.local_stream_url(&cur.url);
                                            let cur_id = cur.id.clone();
                                            let cur_name = cur.name.clone();
                                            let cur_id_lens = cur_id.clone();
                                            let cur_id_share = cur_id.clone();
                                            let cur_id_fav = cur_id.clone();
                                            let cur_id_fav_dbl = cur_id.clone();
                                            let api_fav_dbl = api.clone();
                                            let cur_id_del = cur_id.clone();
                                            let is_fav = gallery_favorites.read().iter().any(|x| x == &cur_id);
                                            let cur_date_label = format_gallery_header_date(cur.modified);
                                            let cur_time_label = format_gallery_header_time(cur.modified);
                                            let cur_size_txt = format_file_size(cur.size);
                                            let cur_res_txt = match (cur.width, cur.height) {
                                                (Some(w), Some(h)) if w > 0 && h > 0 => format!("{w} × {h}"),
                                                _ => "Unknown".to_string(),
                                            };
                                            let film_start = v_idx.saturating_sub(6);
                                            let film_end = (v_idx + 7).min(total_v);
                                            let cur_share_url = cur_stream.clone();
                                            let cur_share_name = cur_name.clone();
                                            let cur_open_player = cur.clone();
                                            let cur_del_path = cur.path.clone();
                                            let cur_del_name = cur.name.clone();
                                            let cur_del_cat = cur.category.clone();
                                            let cur_info_mime = cur.mime.clone();
                                            let cur_info_path = cur.path.clone();
                                            let api_open_gv = api.clone();
                                            let api_fav_gv = api.clone();
                                            rsx! {
                                                div {
                                                    class: if gallery_chrome_visible() { "gv-overlay" } else { "gv-overlay is-immersive" },
                                                    role: "dialog",
                                                    aria_modal: "true",
                                                    ontouchstart: move |e| {
                                                        if let Some(t) = e.touches().first() {
                                                            gallery_touch_start_x.set(Some(t.client_coordinates().x));
                                                        }
                                                    },
                                                    ontouchend: move |e| {
                                                        if gesture_prefs().gallery_swipe != "off" {
                                                            if let (Some(sx), Some(t)) = (gallery_touch_start_x(), e.touches_changed().first()) {
                                                                let dx = t.client_coordinates().x - sx;
                                                                if dx < -30.0 && v_idx + 1 < total_v {
                                                                    gallery_viewer_index.set(Some(v_idx + 1));
                                                                    gallery_info_open.set(false);
                                                                } else if dx > 30.0 && v_idx > 0 {
                                                                    gallery_viewer_index.set(Some(v_idx - 1));
                                                                    gallery_info_open.set(false);
                                                                }
                                                            }
                                                        }
                                                        gallery_touch_start_x.set(None);
                                                    },
                                                    onpointerdown: move |e| {
                                                        if gallery_touch_start_x().is_none() {
                                                            gallery_touch_start_x.set(Some(e.client_coordinates().x));
                                                        }
                                                    },
                                                    onpointerup: move |e| {
                                                        if gesture_prefs().gallery_swipe != "off" {
                                                            if let Some(sx) = gallery_touch_start_x() {
                                                                let dx = e.client_coordinates().x - sx;
                                                                if dx < -30.0 && v_idx + 1 < total_v {
                                                                    gallery_viewer_index.set(Some(v_idx + 1));
                                                                    gallery_info_open.set(false);
                                                                } else if dx > 30.0 && v_idx > 0 {
                                                                    gallery_viewer_index.set(Some(v_idx - 1));
                                                                    gallery_info_open.set(false);
                                                                }
                                                            }
                                                        }
                                                        gallery_touch_start_x.set(None);
                                                    },
                                                    // Top Header: Back + Date (Today/Yesterday) + Time + More
                                                    div { class: "gv-topbar",
                                                        button {
                                                            class: "gv-circle-btn",
                                                            r#type: "button",
                                                            aria_label: "Back to gallery",
                                                            onclick: move |_| {
                                                                gallery_viewer_index.set(None);
                                                                gallery_info_open.set(false);
                                                            },
                                                            Icon { kind: IconKind::ChevronLeft, size: 22 }
                                                        }
                                                        div { class: "gv-date-block",
                                                            span { class: "gv-date-main", "{cur_date_label}" }
                                                            if !cur_time_label.is_empty() {
                                                                span { class: "gv-date-time", "{cur_time_label}" }
                                                            }
                                                        }
                                                        button {
                                                            class: "gv-circle-btn",
                                                            r#type: "button",
                                                            aria_label: "Details",
                                                            onclick: move |_| gallery_info_open.set(!gallery_info_open()),
                                                            Icon { kind: IconKind::MoreVertical, size: 19 }
                                                        }
                                                    }

                                                    // Center Stage (Swipe Right = Next, Left = Prev)
                                                    div {
                                                        class: "gv-stage",
                                                        onclick: move |_| {
                                                            let next = !gallery_chrome_visible();
                                                            gallery_chrome_visible.set(next);
                                                            if !next {
                                                                gallery_info_open.set(false);
                                                            }
                                                        },
                                                        ondoubleclick: move |e| {
                                                            e.stop_propagation();
                                                            match gesture_prefs().gallery_double_tap.as_str() {
                                                                "favorite" => {
                                                                    let now_fav = {
                                                                        let mut favs = gallery_favorites.write();
                                                                        let next = if let Some(pos) = favs.iter().position(|x| x == &cur_id_fav_dbl) {
                                                                            favs.remove(pos);
                                                                            false
                                                                        } else {
                                                                            favs.push(cur_id_fav_dbl.clone());
                                                                            true
                                                                        };
                                                                        persist_gallery_favorites(&favs);
                                                                        next
                                                                    };
                                                                    sync_favorites_to_device(&api_fav_dbl, &[cur_id_fav_dbl.clone()], now_fav);
                                                                }
                                                                "controls" => {
                                                                    let next = !gallery_chrome_visible();
                                                                    gallery_chrome_visible.set(next);
                                                                    if !next {
                                                                        gallery_info_open.set(false);
                                                                    }
                                                                }
                                                                _ => {}
                                                            }
                                                        },
                                                        if v_idx > 0 {
                                                            button {
                                                                class: "gv-nav-arrow left",
                                                                r#type: "button",
                                                                aria_label: "Previous",
                                                                onclick: move |e| {
                                                                    e.stop_propagation();
                                                                    gallery_viewer_index.set(Some(v_idx - 1));
                                                                    gallery_info_open.set(false);
                                                                },
                                                                Icon { kind: IconKind::ChevronLeft, size: 26 }
                                                            }
                                                        }
                                                        if is_cur_vid {
                                                            video {
                                                                key: "gvv-{cur.id}",
                                                                class: "gv-media",
                                                                src: "{cur_stream}",
                                                                controls: true,
                                                                autoplay: true,
                                                                playsinline: true,
                                                            }
                                                        } else {
                                                            img {
                                                                key: "gvi-{cur.id}",
                                                                class: "gv-media gv-media-img",
                                                                src: "{cur_stream}",
                                                                alt: "{cur_name}",
                                                                draggable: "false",
                                                            }
                                                        }
                                                        if v_idx + 1 < total_v {
                                                            button {
                                                                class: "gv-nav-arrow right",
                                                                r#type: "button",
                                                                aria_label: "Next",
                                                                onclick: move |e| {
                                                                    e.stop_propagation();
                                                                    gallery_viewer_index.set(Some(v_idx + 1));
                                                                    gallery_info_open.set(false);
                                                                },
                                                                Icon { kind: IconKind::ChevronRight, size: 26 }
                                                            }
                                                        }

                                                        // Floating Google Lens button (bottom-right above filmstrip)
                                                        button {
                                                            class: "gv-lens-pill",
                                                            r#type: "button",
                                                            onclick: move |e| {
                                                                e.stop_propagation();
                                                                let id_json = serde_json::to_string(&cur_id_lens).unwrap_or_else(|_| "\"\"".to_string());
                                                                spawn(async move {
                                                                    let _ = document::eval(&format!(
                                                                        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'google_lens', itemId: {id_json} }})); }}"
                                                                    ));
                                                                });
                                                                toast.info("Opening in Google Lens…");
                                                            },
                                                            Icon { kind: IconKind::Camera, size: 15 }
                                                            span { "Google Lens" }
                                                        }
                                                    }

                                                    // Optional Details Sheet
                                                    if gallery_info_open() {
                                                        div { class: "gv-info-card",
                                                            strong { "{cur_name}" }
                                                            div { class: "gv-info-row",
                                                                span { "Resolution" }
                                                                span { "{cur_res_txt}" }
                                                            }
                                                            div { class: "gv-info-row",
                                                                span { "Size" }
                                                                span { "{cur_size_txt}" }
                                                            }
                                                            div { class: "gv-info-row",
                                                                span { "Date" }
                                                                span { "{cur_date_label} {cur_time_label}" }
                                                            }
                                                            if !cur_info_mime.trim().is_empty() {
                                                                div { class: "gv-info-row",
                                                                    span { "Format" }
                                                                    span { "{cur_info_mime}" }
                                                                }
                                                            }
                                                            if let Some(ref p) = cur_info_path.as_deref().filter(|s| !s.trim().is_empty()) {
                                                                div { class: "gv-info-row",
                                                                    span { "Path" }
                                                                    span { style: "word-break: break-all; text-align: right;", "{p}" }
                                                                }
                                                            }
                                                        }
                                                    }

                                                    // Filmstrip Thumbnail Scrubber
                                                    div { class: "gv-filmstrip",
                                                        for (fi, fitem) in v_items[film_start..film_end].iter().enumerate() {
                                                            {
                                                                let real_idx = film_start + fi;
                                                                let is_active = real_idx == v_idx;
                                                                let fthumb = format!("/api/media/local-thumb/{}", fitem.id);
                                                                rsx! {
                                                                    button {
                                                                        key: "gvf-{fitem.id}",
                                                                        class: if is_active { "gv-film-thumb active" } else { "gv-film-thumb" },
                                                                        r#type: "button",
                                                                        onclick: move |_| {
                                                                            gallery_viewer_index.set(Some(real_idx));
                                                                            gallery_info_open.set(false);
                                                                        },
                                                                        img {
                                                                            src: "{fthumb}",
                                                                            alt: "{fitem.name}",
                                                                            loading: "lazy",
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }

                                                    // Bottom Floating Glass Action Bar
                                                    div { class: "gv-bottom-bar",
                                                        button {
                                                            class: "gv-circle-btn",
                                                            r#type: "button",
                                                            aria_label: "Share",
                                                            onclick: move |_| {
                                                                let id_json = serde_json::to_string(&cur_id_share).unwrap_or_else(|_| "\"\"".to_string());
                                                                let url_json = serde_json::to_string(&cur_share_url).unwrap_or_else(|_| "\"\"".to_string());
                                                                let name_json = serde_json::to_string(&cur_share_name).unwrap_or_else(|_| "\"\"".to_string());
                                                                spawn(async move {
                                                                    let _ = document::eval(&format!(
                                                                        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'share_media', itemId: {id_json} }})); }} else if (navigator.share) {{ navigator.share({{ title: {name_json}, url: {url_json} }}).catch(()=>{{}}); }}"
                                                                    ));
                                                                });
                                                            },
                                                            Icon { kind: IconKind::Share, size: 20 }
                                                        }

                                                        div { class: "gv-pill-group",
                                                            button {
                                                                class: if is_fav { "gv-pill-btn active" } else { "gv-pill-btn" },
                                                                r#type: "button",
                                                                aria_label: "Favorite",
                                                                onclick: move |_| {
                                                                    let now_fav = {
                                                                        let mut favs = gallery_favorites.write();
                                                                        let next = if let Some(pos) = favs.iter().position(|x| x == &cur_id_fav) {
                                                                            favs.remove(pos);
                                                                            false
                                                                        } else {
                                                                            favs.push(cur_id_fav.clone());
                                                                            true
                                                                        };
                                                                        persist_gallery_favorites(&favs);
                                                                        next
                                                                    };
                                                                    sync_favorites_to_device(&api_fav_gv, &[cur_id_fav.clone()], now_fav);
                                                                },
                                                                svg {
                                                                    view_box: "0 0 24 24",
                                                                    width: "21",
                                                                    height: "21",
                                                                    fill: if is_fav { "#ef4444" } else { "none" },
                                                                    stroke: if is_fav { "#ef4444" } else { "currentColor" },
                                                                    stroke_width: "1.9",
                                                                    stroke_linecap: "round",
                                                                    stroke_linejoin: "round",
                                                                    path { d: "M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z" }
                                                                }
                                                            }
                                                            button {
                                                                class: "gv-pill-btn",
                                                                r#type: "button",
                                                                aria_label: if cur_open_player.category == "video" { "Open in player" } else { "Edit photo" },
                                                                onclick: move |_| {
                                                                    let s_url = api_open_gv.local_stream_url(&cur_open_player.url);
                                                                    if cur_open_player.category == "video" {
                                                                        active_player_item.set(Some(ActivePlayItem {
                                                                            name: cur_open_player.name.clone(),
                                                                            url: s_url,
                                                                            is_local: true,
                                                                            size: Some(cur_open_player.size),
                                                                            modified: cur_open_player.modified,
                                                                            width: cur_open_player.width,
                                                                            height: cur_open_player.height,
                                                                            dpi: None,
                                                                            bit_depth: None,
                                                                            path: cur_open_player.path.clone(),
                                                                        }));
                                                                        gallery_viewer_index.set(None);
                                                                        lf_reopen_after_player.set(true);
                                                                        local_browser_open.set(false);
                                                                    } else {
                                                                        photo_editor_target.set(Some((s_url, cur_open_player.name.clone())));
                                                                    }
                                                                },
                                                                Icon { kind: IconKind::Edit, size: 19 }
                                                            }
                                                            button {
                                                                class: "gv-pill-btn",
                                                                r#type: "button",
                                                                aria_label: "Move to Trash",
                                                                title: "Move to Trash",
                                                                onclick: {
                                                                    let del_path = cur_del_path.clone();
                                                                    let del_name = cur_del_name.clone();
                                                                    let del_kind = match cur_del_cat.to_ascii_lowercase().as_str() {
                                                                        "video" => "video",
                                                                        "audio" => "audio file",
                                                                        _ => "photo",
                                                                    }.to_string();
                                                                    move |_| {
                                                                        gv_delete_confirm.set(Some((
                                                                            cur_id_del.clone(),
                                                                            del_name.clone(),
                                                                            del_path.clone(),
                                                                            del_kind.clone(),
                                                                        )));
                                                                    }
                                                                },
                                                                Icon { kind: IconKind::Trash, size: 19 }
                                                            }
                                                        }

                                                        button {
                                                            class: if gallery_info_open() { "gv-circle-btn active" } else { "gv-circle-btn" },
                                                            r#type: "button",
                                                            aria_label: "Info",
                                                            onclick: move |_| gallery_info_open.set(!gallery_info_open()),
                                                            Icon { kind: IconKind::InfoCircle, size: 20 }
                                                        }
                                                    }
                                                }
                                            }
                                        } else {
                                            rsx! {}
                                        }
                                    }
                                }

                                // View / Sort / Fields / Advanced sheet (MX Player reference)
                                if lf_view_open() {
                                    {
                                        let d = lf_draft.read().clone();
                                        let folders_snap = local_folders.read().clone();
                                        let is_at_root = active_f.is_none();
                                        rsx! {
                                            div {
                                                class: "lf-view-backdrop",
                                                role: "dialog",
                                                aria_modal: "true",
                                                aria_label: "View and sort options",
                                                onclick: move |_| lf_view_open.set(false),
                                                div {
                                                    class: "lf-view-modal",
                                                    onclick: move |e| e.stop_propagation(),
                                                    div { class: "lf-view-head-row",
                                                        span { "View Mode" }
                                                        span { "Layout" }
                                                    }
                                                    div { class: "lf-view-mode-bar",
                                                        div { class: "lf-view-group",
                                                            for (vid, label, icon) in [
                                                                ("all", "All folders", IconKind::Folder),
                                                                ("files", "Files", IconKind::File),
                                                                ("folders", "Folders", IconKind::Layers),
                                                            ] {
                                                                button {
                                                                    key: "vm-{vid}",
                                                                    class: if d.view_mode == vid { "lf-mode-tile active" } else { "lf-mode-tile" },
                                                                    r#type: "button",
                                                                    onclick: move |_| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.view_mode = vid.to_string();
                                                                        lf_draft.set(next);
                                                                    },
                                                                    Icon { kind: icon, size: 20 }
                                                                    span { "{label}" }
                                                                }
                                                            }
                                                        }
                                                        div { class: "lf-view-divider" }
                                                        div { class: "lf-view-group",
                                                            button {
                                                                class: if !d.grid { "lf-mode-tile active" } else { "lf-mode-tile" },
                                                                r#type: "button",
                                                                onclick: move |_| {
                                                                    let mut next = lf_draft.read().clone();
                                                                    next.grid = false;
                                                                    lf_draft.set(next);
                                                                },
                                                                Icon { kind: IconKind::List, size: 20 }
                                                                span { "List" }
                                                            }
                                                            button {
                                                                class: if d.grid { "lf-mode-tile active" } else { "lf-mode-tile" },
                                                                r#type: "button",
                                                                onclick: move |_| {
                                                                    let mut next = lf_draft.read().clone();
                                                                    next.grid = true;
                                                                    lf_draft.set(next);
                                                                },
                                                                Icon { kind: IconKind::Grid, size: 20 }
                                                                span { "Grid" }
                                                            }
                                                        }
                                                    }

                                                    div { class: "lf-view-section-title", "Sort" }
                                                    div { class: "lf-sort-grid",
                                                        for (sid, label, icon) in [
                                                            ("title", "Title", IconKind::Edit),
                                                            ("date", "Date", IconKind::Refresh),
                                                            ("length", "Length", IconKind::Video),
                                                            ("size", "Size", IconKind::Archive),
                                                            ("resolution", "Resolution", IconKind::AspectRatio),
                                                            ("type", "Type", IconKind::File),
                                                        ] {
                                                            button {
                                                                key: "sort-{sid}",
                                                                class: if d.sort_by == sid { "lf-sort-tile active" } else { "lf-sort-tile" },
                                                                r#type: "button",
                                                                onclick: move |_| {
                                                                    let mut next = lf_draft.read().clone();
                                                                    next.sort_by = sid.to_string();
                                                                    lf_draft.set(next);
                                                                },
                                                                Icon { kind: icon, size: 19 }
                                                                span { "{label}" }
                                                            }
                                                        }
                                                    }

                                                    div { class: "lf-dir-toggle",
                                                        button {
                                                            class: if d.ascending { "lf-dir-btn active" } else { "lf-dir-btn" },
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                let mut next = lf_draft.read().clone();
                                                                next.ascending = true;
                                                                lf_draft.set(next);
                                                            },
                                                            Icon { kind: IconKind::ArrowUp, size: 14 }
                                                            span { "Ascending" }
                                                        }
                                                        button {
                                                            class: if !d.ascending { "lf-dir-btn active" } else { "lf-dir-btn" },
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                let mut next = lf_draft.read().clone();
                                                                next.ascending = false;
                                                                lf_draft.set(next);
                                                            },
                                                            Icon { kind: IconKind::ArrowDown, size: 14 }
                                                            span { "Descending" }
                                                        }
                                                    }

                                                    button {
                                                        class: "lf-accordion-head",
                                                        r#type: "button",
                                                        onclick: move |_| lf_fields_open.set(!lf_fields_open()),
                                                        span { "Fields" }
                                                        Icon { kind: if lf_fields_open() { IconKind::ChevronUp } else { IconKind::ChevronDown }, size: 17 }
                                                    }
                                                    if lf_fields_open() {
                                                        div { class: "lf-fields-grid",
                                                            label { class: "lf-check-item",
                                                                input {
                                                                    r#type: "checkbox",
                                                                    checked: d.show_thumb,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_thumb = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                                span { "Thumbnail" }
                                                            }
                                                            label { class: "lf-check-item",
                                                                input {
                                                                    r#type: "checkbox",
                                                                    checked: d.show_length,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_length = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                                span { "Length" }
                                                            }
                                                            label { class: "lf-check-item",
                                                                input {
                                                                    r#type: "checkbox",
                                                                    checked: d.show_ext,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_ext = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                                span { "File extension" }
                                                            }
                                                            label { class: "lf-check-item",
                                                                input {
                                                                    r#type: "checkbox",
                                                                    checked: d.show_resolution,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_resolution = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                                span { "Resolution" }
                                                            }
                                                            label { class: "lf-check-item",
                                                                input {
                                                                    r#type: "checkbox",
                                                                    checked: d.show_size,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_size = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                                span { "Size" }
                                                            }
                                                            label { class: "lf-check-item",
                                                                input {
                                                                    r#type: "checkbox",
                                                                    checked: d.show_date,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_date = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                                span { "Date" }
                                                            }
                                                        }
                                                    }

                                                    button {
                                                        class: "lf-accordion-head",
                                                        r#type: "button",
                                                        onclick: move |_| lf_adv_open.set(!lf_adv_open()),
                                                        span { "Advanced" }
                                                        Icon { kind: if lf_adv_open() { IconKind::ChevronUp } else { IconKind::ChevronDown }, size: 17 }
                                                    }
                                                    if lf_adv_open() {
                                                        div { class: "lf-adv-list",
                                                            label { class: "lf-switch-row",
                                                                span { "Display length over thumbnail" }
                                                                input {
                                                                    class: "lf-switch-input",
                                                                    r#type: "checkbox",
                                                                    checked: d.length_on_thumb,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.length_on_thumb = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                            }
                                                            label { class: "lf-switch-row",
                                                                span { "Show hidden files and folders" }
                                                                input {
                                                                    class: "lf-switch-input",
                                                                    r#type: "checkbox",
                                                                    checked: d.show_hidden,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.show_hidden = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                            }
                                                            label { class: "lf-switch-row",
                                                                span { "Recognize .nomedia" }
                                                                input {
                                                                    class: "lf-switch-input",
                                                                    r#type: "checkbox",
                                                                    checked: d.recognize_nomedia,
                                                                    onchange: move |e| {
                                                                        let mut next = lf_draft.read().clone();
                                                                        next.recognize_nomedia = e.checked();
                                                                        lf_draft.set(next);
                                                                    },
                                                                }
                                                            }
                                                        }
                                                    }

                                                    div { class: "lf-view-footer",
                                                        button {
                                                            class: "lf-footer-btn cancel",
                                                            r#type: "button",
                                                            onclick: move |_| lf_view_open.set(false),
                                                            "Cancel"
                                                        }
                                                        button {
                                                            class: "lf-footer-btn done",
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                let next = lf_draft.read().clone();
                                                                let needs_files = next.view_mode == "files" && is_at_root;
                                                                local_browser_grid.set(next.grid);
                                                                save_lf_prefs(&next);
                                                                lf_prefs.set(next);
                                                                lf_view_open.set(false);
                                                                if needs_files {
                                                                    let api_f = api_view_done.clone();
                                                                    let fids: Vec<String> = folders_snap.iter().take(12).map(|f| f.id.clone()).collect();
                                                                    lf_all_files_loading.set(true);
                                                                    spawn(async move {
                                                                        let mut merged: Vec<LocalFolderItem> = Vec::new();
                                                                        let mut fav_supported = false;
                                                                        for fid in fids {
                                                                            if let Ok(res) = api_f.list_local_folder_items(&fid).await {
                                                                                if res.favorite_supported {
                                                                                    fav_supported = true;
                                                                                }
                                                                                merged.extend(res.items);
                                                                            }
                                                                        }
                                                                        if fav_supported {
                                                                            let mut fav_sig = gallery_favorites;
                                                                            merge_media_store_favorites(&mut fav_sig, &merged, true);
                                                                        }
                                                                        lf_all_files.set(merged);
                                                                        lf_all_files_loading.set(false);
                                                                    });
                                                                }
                                                            },
                                                            "Done"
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

            // Phase 10B: Media Manager Modal (MX Player reference)
            if media_manager_open() {
                {
                    let srv = media_list.read().clone();
                    let loc = local_library.read().clone();
                    let mut video_bytes: u64 = srv.video.iter().map(|f| f.size).sum();
                    let mut audio_bytes: u64 = srv.audio.iter().map(|f| f.size).sum();
                    let mut image_bytes: u64 = srv.image.iter().map(|f| f.size).sum();
                    for item in &loc {
                        match item.category {
                            MediaCategory::Video => video_bytes += item.size,
                            MediaCategory::Audio => audio_bytes += item.size,
                            MediaCategory::Image => image_bytes += item.size,
                            MediaCategory::All => {}
                        }
                    }
                    let total_bytes = video_bytes + audio_bytes + image_bytes;
                    let safe_total = total_bytes.max(1) as f64;
                    let vid_pct = (video_bytes as f64 / safe_total * 100.0).clamp(0.0, 100.0);
                    let aud_pct = (audio_bytes as f64 / safe_total * 100.0).clamp(0.0, 100.0);
                    let img_pct = (image_bytes as f64 / safe_total * 100.0).clamp(0.0, 100.0);

                    let mut pool: Vec<DisplayItem> = Vec::new();
                    for f in &srv.video {
                        pool.push(DisplayItem {
                            name: f.name.clone(),
                            size: f.size,
                            category: MediaCategory::Video,
                            url: api.media_url(&f.name),
                            is_local: false,
                            meta: format_meta(f),
                            modified: f.modified,
                            duration: f.duration,
                            width: f.width,
                            height: f.height,
                            codec: f.codec.clone(),
                            dpi: f.dpi,
                            bit_depth: f.bit_depth,
                            path: f.path.clone(),
                        });
                    }
                    for f in &srv.audio {
                        pool.push(DisplayItem {
                            name: f.name.clone(),
                            size: f.size,
                            category: MediaCategory::Audio,
                            url: api.media_url(&f.name),
                            is_local: false,
                            meta: format_meta(f),
                            modified: f.modified,
                            duration: f.duration,
                            width: None,
                            height: None,
                            codec: None,
                            dpi: None,
                            bit_depth: None,
                            path: f.path.clone(),
                        });
                    }
                    for f in &srv.image {
                        pool.push(DisplayItem {
                            name: f.name.clone(),
                            size: f.size,
                            category: MediaCategory::Image,
                            url: api.media_url(&f.name),
                            is_local: false,
                            meta: format_meta(f),
                            modified: f.modified,
                            duration: None,
                            width: f.width,
                            height: f.height,
                            codec: None,
                            dpi: f.dpi,
                            bit_depth: f.bit_depth,
                            path: f.path.clone(),
                        });
                    }
                    for f in &loc {
                        pool.push(DisplayItem {
                            name: f.name.clone(),
                            size: f.size,
                            category: f.category,
                            url: f.url.clone(),
                            is_local: true,
                            meta: "Local".to_string(),
                            modified: f.modified,
                            duration: None,
                            width: None,
                            height: None,
                            codec: None,
                            dpi: None,
                            bit_depth: None,
                            path: None,
                        });
                    }

                    const LARGE_BYTES: u64 = 50 * 1024 * 1024;
                    let large_bytes: u64 = pool.iter().filter(|i| i.size >= LARGE_BYTES).map(|i| i.size).sum();
                    let large_count = pool.iter().filter(|i| i.size >= LARGE_BYTES).count();
                    let rec = recently_played.read().clone();
                    let tab = media_manager_tab.read().clone();
                    let mut shown: Vec<DisplayItem> = match tab.as_str() {
                        "recent" => {
                            let mut out = Vec::new();
                            for name in &rec {
                                if let Some(found) = pool.iter().find(|i| &i.name == name) {
                                    out.push(found.clone());
                                }
                            }
                            out
                        }
                        "large" => {
                            let mut out = pool.clone();
                            out.sort_by(|a, b| b.size.cmp(&a.size));
                            out.truncate(30);
                            out
                        }
                        "added" => {
                            let mut out = pool.clone();
                            out.sort_by(|a, b| {
                                b.modified
                                    .unwrap_or(0.0)
                                    .partial_cmp(&a.modified.unwrap_or(0.0))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            });
                            out.truncate(30);
                            out
                        }
                        _ => pool
                            .iter()
                            .filter(|i| !rec.contains(&i.name) && i.category != MediaCategory::Image)
                            .cloned()
                            .collect(),
                    };
                    shown.truncate(40);
                    let section_heading = match tab.as_str() {
                        "recent" => "Recently Played",
                        "large" => "Large Files (Cleanup Candidates)",
                        "added" => "Recently Added",
                        _ => "Haven't Played",
                    };

                    rsx! {
                        div {
                            class: "modal-backdrop mm-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            aria_label: "Media Manager",
                            onclick: move |_| media_manager_open.set(false),
                            div {
                                class: "mm-shell",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "lf-topbar",
                                    div { class: "lf-topbar-left",
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            aria_label: "Close Media Manager",
                                            onclick: move |_| media_manager_open.set(false),
                                            Icon { kind: IconKind::ChevronLeft, size: 22 }
                                        }
                                        h2 { class: "lf-title", "Media Manager" }
                                    }
                                }

                                div { class: "mm-body",
                                    div { class: "mm-storage-card",
                                        div { class: "mm-storage-top",
                                            if let Some((used_b, total_b)) = device_storage() {
                                                span { "Device storage" }
                                                span { class: "mm-storage-total", "Used {format_file_size(used_b)} / {format_file_size(total_b)}" }
                                            } else {
                                                span { "Library storage" }
                                                span { class: "mm-storage-total", "{format_file_size(total_bytes)}" }
                                            }
                                        }
                                        if let Some((used_b, total_b)) = device_storage() {
                                            div { class: "mm-storage-bar",
                                                div {
                                                    class: "mm-seg video",
                                                    style: "width: {((used_b as f64 / total_b.max(1) as f64) * 100.0).clamp(0.0, 100.0):.2}%;",
                                                }
                                            }
                                        } else {
                                            div { class: "mm-storage-bar",
                                                div { class: "mm-seg video", style: "width: {vid_pct:.2}%;" }
                                                div { class: "mm-seg audio", style: "width: {aud_pct:.2}%;" }
                                                div { class: "mm-seg image", style: "width: {img_pct:.2}%;" }
                                            }
                                        }
                                        div { class: "mm-storage-breakdown",
                                            div { class: "mm-break-item",
                                                span { class: "mm-dot video" }
                                                div {
                                                    strong { "Video" }
                                                    span { "{format_file_size(video_bytes)}" }
                                                }
                                            }
                                            div { class: "mm-break-item",
                                                span { class: "mm-dot audio" }
                                                div {
                                                    strong { "Music" }
                                                    span { "{format_file_size(audio_bytes)}" }
                                                }
                                            }
                                            div { class: "mm-break-item",
                                                span { class: "mm-dot image" }
                                                div {
                                                    strong { "Image" }
                                                    span { "{format_file_size(image_bytes)}" }
                                                }
                                            }
                                        }
                                    }

                                    div { class: "mm-cleanup-banner",
                                        div { class: "mm-cleanup-text",
                                            strong { "Clean up for more space" }
                                            span {
                                                if large_count > 0 {
                                                    "{format_file_size(large_bytes)} in {large_count} large files (≥50 MB)"
                                                } else {
                                                    "No files ≥50 MB in current library"
                                                }
                                            }
                                        }
                                        button {
                                            class: "mm-clean-btn",
                                            r#type: "button",
                                            onclick: move |_| media_manager_tab.set("large".to_string()),
                                            "Clean"
                                        }
                                    }

                                    div { class: "mm-quick-tiles",
                                        button {
                                            class: if tab == "recent" { "mm-tile active" } else { "mm-tile" },
                                            r#type: "button",
                                            onclick: move |_| media_manager_tab.set("recent".to_string()),
                                            Icon { kind: IconKind::Play, size: 22 }
                                            span { "Recently Played" }
                                        }
                                        button {
                                            class: if tab == "large" { "mm-tile active" } else { "mm-tile" },
                                            r#type: "button",
                                            onclick: move |_| media_manager_tab.set("large".to_string()),
                                            Icon { kind: IconKind::Archive, size: 22 }
                                            span { "Large Files" }
                                        }
                                        button {
                                            class: if tab == "added" { "mm-tile active" } else { "mm-tile" },
                                            r#type: "button",
                                            onclick: move |_| media_manager_tab.set("added".to_string()),
                                            Icon { kind: IconKind::Plus, size: 22 }
                                            span { "Recently Added" }
                                        }
                                    }

                                    div { class: "mm-section-head",
                                        h3 { "{section_heading}" }
                                        if tab != "haven_t_played" {
                                            button {
                                                class: "lf-footer-btn cancel",
                                                r#type: "button",
                                                onclick: move |_| media_manager_tab.set("haven_t_played".to_string()),
                                                "Unplayed"
                                            }
                                        }
                                    }

                                    if shown.is_empty() {
                                        div { class: "lf-empty",
                                            Icon { kind: IconKind::Media, size: 32 }
                                            p { "Nothing to show in {section_heading}." }
                                        }
                                    } else {
                                        div { class: "mm-grid",
                                            for entry in shown {
                                                {
                                                    let play_item = play_item_from_display(&entry);
                                                    let del_name = entry.name.clone();
                                                    let del_local = entry.is_local;
                                                    let dur_label = entry.duration.map(format_duration);
                                                    let sz_label = format_file_size(entry.size);
                                                    let is_vid = entry.category == MediaCategory::Video;
                                                    let is_aud = entry.category == MediaCategory::Audio;
                                                    let is_img = entry.category == MediaCategory::Image;
                                                    let thumb_url = entry.url.clone();
                                                    rsx! {
                                                        div { key: "mm-{entry.name}-{entry.is_local}", class: "mm-card",
                                                            button {
                                                                class: "mm-card-thumb",
                                                                r#type: "button",
                                                                onclick: move |_| {
                                                                    active_player_item.set(Some(play_item.clone()));
                                                                    media_manager_open.set(false);
                                                                },
                                                                if is_img {
                                                                    img { src: "{thumb_url}", alt: "{entry.name}" }
                                                                } else if is_aud {
                                                                    Icon { kind: IconKind::Music, size: 28 }
                                                                } else if is_vid {
                                                                    Icon { kind: IconKind::Play, size: 28 }
                                                                }
                                                                if let Some(d) = dur_label {
                                                                    span { class: "mm-dur-badge", "{d}" }
                                                                }
                                                            }
                                                            div { class: "mm-card-foot",
                                                                div { class: "mm-card-info",
                                                                    span { class: "mm-card-title", title: "{entry.name}", "{entry.name}" }
                                                                    span { class: "mm-card-size", "{sz_label}" }
                                                                }
                                                                button {
                                                                    class: "mx-icon-btn sm",
                                                                    r#type: "button",
                                                                    title: if del_local { "Remove from list" } else { "Delete file" },
                                                                    aria_label: if del_local { "Remove from local list" } else { "Delete file" },
                                                                    onclick: move |_| {
                                                                        delete_target.set(Some((del_name.clone(), del_local)));
                                                                    },
                                                                    Icon { kind: IconKind::Trash, size: 15 }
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

            // Phase 10B: Utility Hub Menu Modal (MX Player reference, 100% offline-honest)
            if hub_menu_open() {
                {
                    let api_hub_folders = api.clone();
                    let nav_vault = nav.clone();
                    let nav_settings = nav.clone();
                    let nav_convert = nav.clone();
                    rsx! {
                        div {
                            class: "modal-backdrop mm-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            aria_label: "FastMojo Hub",
                            onclick: move |_| hub_menu_open.set(false),
                            div {
                                class: "hub-shell",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "lf-topbar",
                                    div { class: "lf-topbar-left",
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            aria_label: "Close Hub",
                                            onclick: move |_| hub_menu_open.set(false),
                                            Icon { kind: IconKind::ChevronLeft, size: 22 }
                                        }
                                        h2 { class: "lf-title", "FastMojo Hub" }
                                    }
                                }

                                div { class: "hub-body",
                                    div { class: "hub-tile-grid",
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                nav_convert.push(Route::Convert {});
                                            },
                                            Icon { kind: IconKind::Download, size: 22 }
                                            span { "Downloads" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: {
                                                let api_tx = api.clone();
                                                move |_| {
                                                    hub_menu_open.set(false);
                                                    transfer_modal_open.set(true);
                                                    if transfer_session.peek().is_none() {
                                                        transfer_busy.set(true);
                                                        let api_c = api_tx.clone();
                                                        spawn(async move {
                                                            match api_c.create_transfer(&[]).await {
                                                                Ok(sess) => {
                                                                    transfer_files.set(sess.files.clone());
                                                                    transfer_session.set(Some(sess));
                                                                }
                                                                Err(e) => toast.error(format!("Transfer start failed: {e}")),
                                                            }
                                                            transfer_busy.set(false);
                                                        });
                                                    }
                                                }
                                            },
                                            Icon { kind: IconKind::Share, size: 22 }
                                            span { "File Transfer" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                nav_vault.push(Route::Vault {});
                                            },
                                            Icon { kind: IconKind::Lock, size: 22 }
                                            span { "Vault" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                filter.set(MediaCategory::Video);
                                            },
                                            Icon { kind: IconKind::Playlist, size: 22 }
                                            span { "Videos" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                media_manager_open.set(true);
                                            },
                                            Icon { kind: IconKind::Layers, size: 22 }
                                            span { "Media Manager" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                networks_modal_open.set(true);
                                            },
                                            Icon { kind: IconKind::Server, size: 22 }
                                            span { "Local Network" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                if music_player.current.peek().is_some() {
                                                    music_player.expanded.set(true);
                                                } else {
                                                    filter.set(MediaCategory::Audio);
                                                }
                                            },
                                            Icon { kind: IconKind::Music, size: 22 }
                                            span { "Music Player" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                local_browser_open.set(true);
                                                local_folders_loading.set(true);
                                                let api_f = api_hub_folders.clone();
                                                spawn(async move {
                                                    match api_f.list_local_folders().await {
                                                        Ok(res) => {
                                                            local_folders_supported.set(res.supported);
                                                            local_folders_perm_req.set(res.permission_required);
                                                            local_folders.set(res.folders);
                                                        }
                                                        Err(e) => local_folders_error.set(Some(e)),
                                                    }
                                                    local_folders_loading.set(false);
                                                });
                                            },
                                            Icon { kind: IconKind::Folder, size: 22 }
                                            span { "Folders" }
                                        }
                                        button {
                                            class: "hub-tile",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                server_sync_info_open.set(true);
                                            },
                                            Icon { kind: IconKind::Cloud, size: 22 }
                                            span { "Server Sync" }
                                        }
                                    }

                                    div { class: "hub-list-card",
                                        button {
                                            class: "hub-row-btn",
                                            r#type: "button",
                                            onclick: move |_| {
                                                let next = match theme_state.mode.read().as_str() {
                                                    "light" => "dark",
                                                    "dark" => "flux",
                                                    _ => "light",
                                                };
                                                theme_state.mode.set(next.to_string());
                                                toast.info(format!("Theme: {next}"));
                                            },
                                            div { class: "hub-row-left",
                                                Icon { kind: IconKind::Sun, size: 18 }
                                                span { "App Theme" }
                                            }
                                            Icon { kind: IconKind::ChevronRight, size: 16 }
                                        }
                                        button {
                                            class: "hub-row-btn",
                                            r#type: "button",
                                            onclick: move |_| {
                                                hub_menu_open.set(false);
                                                nav_settings.push(Route::Settings {});
                                            },
                                            div { class: "hub-row-left",
                                                Icon { kind: IconKind::Settings, size: 18 }
                                                span { "Settings" }
                                            }
                                            Icon { kind: IconKind::ChevronRight, size: 16 }
                                        }
                                        button {
                                            class: "hub-row-btn",
                                            r#type: "button",
                                            disabled: checking_update_hub(),
                                            onclick: {
                                                let api_u = api.clone();
                                                move |_| {
                                                    hub_menu_open.set(false);
                                                    let api = api_u.clone();
                                                    checking_update_hub.set(true);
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
                                                        checking_update_hub.set(false);
                                                    });
                                                }
                                            },
                                            div { class: "hub-row-left",
                                                Icon { kind: IconKind::Download, size: 18 }
                                                span { if checking_update_hub() { "Checking…" } else { "Check for Updates" } }
                                            }
                                            Icon { kind: IconKind::ChevronRight, size: 16 }
                                        }
                                        a {
                                            class: "hub-row-btn",
                                            href: "https://github.com/Jayanth0721/FastMojoApp-FMA/blob/main/LICENSE",
                                            target: "_blank",
                                            rel: "noopener noreferrer",
                                            div { class: "hub-row-left",
                                                Icon { kind: IconKind::InfoCircle, size: 18 }
                                                span { "Legal (AGPL-3.0)" }
                                            }
                                            Icon { kind: IconKind::ChevronRight, size: 16 }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Phase 10C: Host Wi-Fi File Transfer Modal (5-min QR / 6-digit PIN)
            if transfer_modal_open() {
                {
                    let api_tx_stop = api.clone();
                    let api_tx_new = api.clone();
                    let api_tx_up = api.clone();
                    let sess_opt = transfer_session.read().clone();
                    let files_snap = transfer_files.read().clone();
                    rsx! {
                        div {
                            class: "modal-backdrop mm-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            aria_label: "Wi-Fi File Transfer",
                            onclick: move |_| transfer_modal_open.set(false),
                            div {
                                class: "mm-shell",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "lf-topbar",
                                    div { class: "lf-topbar-left",
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            aria_label: "Close File Transfer",
                                            onclick: move |_| transfer_modal_open.set(false),
                                            Icon { kind: IconKind::ChevronLeft, size: 22 }
                                        }
                                        h2 { class: "lf-title", "Wi-Fi File Transfer" }
                                    }
                                    button {
                                        class: "mx-icon-btn",
                                        r#type: "button",
                                        title: "New QR / PIN session",
                                        aria_label: "Start new transfer session",
                                        onclick: move |_| {
                                            let api_c = api_tx_new.clone();
                                            transfer_busy.set(true);
                                            spawn(async move {
                                                match api_c.create_transfer(&[]).await {
                                                    Ok(sess) => {
                                                        transfer_files.set(sess.files.clone());
                                                        transfer_session.set(Some(sess));
                                                    }
                                                    Err(e) => toast.error(e),
                                                }
                                                transfer_busy.set(false);
                                            });
                                        },
                                        Icon { kind: IconKind::Refresh, size: 18 }
                                    }
                                }
                                div { class: "mm-body",
                                    if let Some(sess) = sess_opt {
                                        div { class: "transfer-host-qr",
                                            div { class: "party-qr-box", dangerous_inner_html: "{sess.qr_svg}" }
                                            div { class: "transfer-host-meta",
                                                span { class: "transfer-pin-label", "6-Digit PIN (5 min)" }
                                                strong { class: "transfer-pin-code", "{sess.pin}" }
                                                span { class: "transfer-sub", "Same Wi-Fi • 0 GB internet data" }
                                                button {
                                                    class: "button secondary sm",
                                                    r#type: "button",
                                                    onclick: {
                                                        let u = sess.join_url.clone();
                                                        move |_| {
                                                            let js = format!("navigator.clipboard && navigator.clipboard.writeText({}).catch(()=>{{}});", serde_json::to_string(&u).unwrap_or_default());
                                                            let _ = document::eval(&js);
                                                            toast.success("Transfer link copied");
                                                        }
                                                    },
                                                    "Copy Link"
                                                }
                                            }
                                        }

                                        div { class: "transfer-host-actions",
                                            label {
                                                class: "button primary sm",
                                                r#for: "host-transfer-upload",
                                                Icon { kind: IconKind::Upload, size: 15 }
                                                span { "Share Files" }
                                            }
                                            input {
                                                id: "host-transfer-upload",
                                                class: "sr-only",
                                                r#type: "file",
                                                multiple: true,
                                                onchange: {
                                                    let sid = sess.session_id.clone();
                                                    let tk = sess.session_token.clone();
                                                    move |ev| {
                                                        let picked = ev.files();
                                                        if picked.is_empty() { return; }
                                                        let api_c = api_tx_up.clone();
                                                        let sid_c = sid.clone();
                                                        let tk_c = tk.clone();
                                                        transfer_busy.set(true);
                                                        spawn(async move {
                                                            let mut payload = Vec::new();
                                                            for f in picked {
                                                                if let Ok(b) = f.read_bytes().await {
                                                                    payload.push((f.name(), b.to_vec()));
                                                                }
                                                            }
                                                            if let Err(e) = api_c.upload_transfer_files(&sid_c, &tk_c, payload).await {
                                                                toast.error(e);
                                                            } else if let Ok(res) = api_c.list_transfer_files(&sid_c, &tk_c).await {
                                                                transfer_files.set(res.files);
                                                                toast.success("Shared in transfer session");
                                                            }
                                                            transfer_busy.set(false);
                                                        });
                                                    }
                                                },
                                            }
                                            button {
                                                class: "button danger sm",
                                                r#type: "button",
                                                onclick: {
                                                    let sid = sess.session_id.clone();
                                                    move |_| {
                                                        let api_c = api_tx_stop.clone();
                                                        let sid_c = sid.clone();
                                                        spawn(async move {
                                                            let _ = api_c.stop_transfer(&sid_c).await;
                                                            if let Ok(list) = api_c.list_media().await {
                                                                media_list.set(list);
                                                            }
                                                        });
                                                        transfer_session.set(None);
                                                        transfer_files.set(Vec::new());
                                                        transfer_modal_open.set(false);
                                                        toast.info("Transfer session stopped");
                                                    }
                                                },
                                                "Stop Transfer"
                                            }
                                        }

                                        div { class: "transfer-file-list",
                                            if files_snap.is_empty() {
                                                p { class: "muted", "Scan the QR code from any phone or PC browser on the same Wi-Fi to send or receive files directly." }
                                            } else {
                                                for f in files_snap {
                                                    {
                                                        let dl_url = api.transfer_download_url(&sess.session_id, &f.id, &sess.session_token);
                                                        let sz = format_file_size(f.size);
                                                        rsx! {
                                                            div { key: "htf-{f.id}", class: "transfer-file-row",
                                                                div { class: "transfer-file-meta",
                                                                    strong { "{f.name}" }
                                                                    span { "{sz} • {f.source}" }
                                                                }
                                                                a {
                                                                    class: "button secondary sm",
                                                                    href: "{dl_url}",
                                                                    download: "{f.name}",
                                                                    "Save"
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    } else if transfer_busy() {
                                        div { class: "lf-empty", p { "Starting local Wi-Fi transfer…" } }
                                    } else {
                                        div { class: "lf-empty", p { "Could not start transfer session." } }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Phase 10C: Networks Screen (MX Player reference + honest protocol status)
            if networks_modal_open() {
                {
                    let api_net_nas = api.clone();
                    rsx! {
                        div {
                            class: "modal-backdrop mm-backdrop",
                            role: "dialog",
                            aria_modal: "true",
                            aria_label: "Networks",
                            onclick: move |_| networks_modal_open.set(false),
                            div {
                                class: "mm-shell",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "lf-topbar",
                                    div { class: "lf-topbar-left",
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            aria_label: "Close Networks",
                                            onclick: move |_| networks_modal_open.set(false),
                                            Icon { kind: IconKind::ChevronLeft, size: 22 }
                                        }
                                        h2 { class: "lf-title", "Networks" }
                                    }
                                }
                                div { class: "networks-banner",
                                    div { class: "networks-icons",
                                        Icon { kind: IconKind::Server, size: 30 }
                                        Icon { kind: IconKind::Link, size: 18 }
                                        Icon { kind: IconKind::Folder, size: 30 }
                                    }
                                    span { class: "networks-label", "SUPPORTED PROTOCOLS" }
                                    div { class: "networks-protos", "WEBDAV  |  SMB  |  FTP  |  FTPS  |  SFTP" }
                                }
                                div { class: "mm-body",
                                    div { class: "networks-howto",
                                        h3 { "How to use?" }
                                        p { "1. Connect to CasaOS, TrueNAS, or any home NAS via WebDAV right now." }
                                        p { "2. For direct phone ↔ PC transfers with no NAS, open Hub → File Transfer (QR / 6-digit PIN)." }
                                    }
                                    button {
                                        class: "button primary",
                                        r#type: "button",
                                        onclick: move |_| {
                                            networks_modal_open.set(false);
                                            remote_browser_open.set(true);
                                            remote_loading.set(true);
                                            remote_error.set(None);
                                            remote_offline.set(false);
                                            let api_c = api_net_nas.clone();
                                            let path = remote_path().clone();
                                            spawn(async move {
                                                match api_c.browse_cloud("casaos_nas", &path).await {
                                                    Ok(res) => {
                                                        remote_files.set(res.files);
                                                        remote_offline.set(res.offline.unwrap_or(false));
                                                        remote_error.set(res.error);
                                                    }
                                                    Err(e) => {
                                                        remote_files.set(Vec::new());
                                                        remote_offline.set(false);
                                                        remote_error.set(Some(e));
                                                    }
                                                }
                                                remote_loading.set(false);
                                            });
                                        },
                                        Icon { kind: IconKind::Plus, size: 16 }
                                        span { "Open WebDAV / Home NAS" }
                                    }
                                    div { class: "transfer-alert info",
                                        "Protocol status: WebDAV is live today. Native SMB, FTP, FTPS, and SFTP clients require extra platform libraries and OS-encrypted credential storage (Keystore / Windows Vault) and are not enabled yet."
                                    }
                                }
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
                                    span { class: "feature-bullet",
                                    Icon { kind: IconKind::Server, size: 16 }
                                }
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
                                            remote_error.set(None);
                                            remote_offline.set(false);
                                            let api = api.clone();
                                            let path = remote_path().clone();
                                            spawn(async move {
                                                match api.browse_cloud("casaos_nas", &path).await {
                                                    Ok(res) => {
                                                        remote_files.set(res.files);
                                                        remote_offline.set(res.offline.unwrap_or(false));
                                                        remote_error.set(res.error);
                                                    }
                                                    Err(e) => {
                                                        remote_files.set(Vec::new());
                                                        remote_offline.set(false);
                                                        remote_error.set(Some(e));
                                                    }
                                                }
                                                remote_loading.set(false);
                                            });
                                        }
                                    },
                                    Icon { kind: IconKind::Refresh, size: 13 }
                                    span { "Refresh" }
                                }
                            }

                            if let Some(nas_name) = nas_importing.read().clone() {
                                div { class: "server-sync-upload-banner", style: "margin-bottom: 10px;",
                                    div { class: "sync-banner-info",
                                        Icon { kind: IconKind::Download, size: 20 }
                                        div { class: "sync-banner-text",
                                            strong { "Importing {nas_name} from NAS…" }
                                            p { "Copying media to local library. Please wait until transfer completes." }
                                            div { class: "queue-progress-track", style: "margin-top: 6px; width: 100%;",
                                                div { class: "queue-progress-fill", style: "width: 68%;" }
                                            }
                                        }
                                    }
                                }
                            }

                            if remote_loading() {
                                p { class: "status-text", "Fetching remote directory from WebDAV/NAS…" }
                            } else if let Some(err) = remote_error.read().clone() {
                                div { class: "remote-error-banner",
                                    if remote_offline() {
                                        span { class: "fs-offline-chip",
                                            Icon { kind: IconKind::Alert, size: 12 }
                                            "Offline"
                                        }
                                    }
                                    span { "{err}" }
                                }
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
                                                                remote_error.set(None);
                                                                remote_offline.set(false);
                                                                let api = api.clone();
                                                                spawn(async move {
                                                                    match api.browse_cloud("casaos_nas", &p_target).await {
                                                                        Ok(res) => {
                                                                            remote_files.set(res.files);
                                                                            remote_offline.set(res.offline.unwrap_or(false));
                                                                            remote_error.set(res.error);
                                                                        }
                                                                        Err(e) => {
                                                                            remote_files.set(Vec::new());
                                                                            remote_offline.set(false);
                                                                            remote_error.set(Some(e));
                                                                        }
                                                                    }
                                                                    remote_loading.set(false);
                                                                });
                                                            } else {
                                                                if nas_importing.read().is_some() {
                                                                    return;
                                                                }
                                                                // Import and add to library
                                                                let api = api.clone();
                                                                let p_import = p.clone();
                                                                let t = n.clone();
                                                                nas_importing.set(Some(t.clone()));
                                                                spawn(async move {
                                                                    toast.info(format!("Importing {t} from NAS…"));
                                                                    match api.import_cloud("casaos_nas", &p_import).await {
                                                                        Ok(res) if res.success => {
                                                                            toast.success(format!("Imported {t} to library!"));
                                                                            if let Ok(list) = api.list_media().await {
                                                                                media_list.set(list);
                                                                            }
                                                                            remote_browser_open.set(false);
                                                                        }
                                                                        Ok(res) => {
                                                                            let msg = res.message.unwrap_or_else(|| format!("Failed to import {t}"));
                                                                            remote_offline.set(res.offline.unwrap_or(false));
                                                                            remote_error.set(Some(msg.clone()));
                                                                            toast.error(msg);
                                                                        }
                                                                        Err(e) => {
                                                                            remote_error.set(Some(e.clone()));
                                                                            toast.error(e);
                                                                        }
                                                                    }
                                                                    nas_importing.set(None);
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
                                                        } else if nas_importing.read().as_deref() == Some(item_name.as_str()) {
                                                            span { class: "badge badge-warning", "Importing…" }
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
            if let Some((ed_url, ed_name)) = photo_editor_target() {
                super::photo_editor::PhotoEditorModal {
                    image_url: ed_url,
                    filename: ed_name,
                    on_close: move |_| photo_editor_target.set(None),
                }
            }
        }
    }
}

#[component]
fn FilterTab(
    label: &'static str,
    count: usize,
    active: bool,
    onclick: EventHandler<MouseEvent>,
) -> Element {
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

