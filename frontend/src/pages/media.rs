use dioxus::prelude::*;

use super::media_helpers::*;
use crate::api::types::{
    LocalFolderItem, LocalMediaFolder, MediaAudioTrack, MediaSubtitleTrack,
    NormalStreamEnableResponse, PartyCreateResponse, TransferCreateResponse, TransferFileEntry,
};
use crate::api::{use_api_client, ApiClient, MediaListResponse};
use crate::app::{HandoffState, Route, ThemeState, UpdateState};
use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::gesture_prefs::load_gesture_prefs;
use crate::components::icons::{Icon, IconKind};
use crate::components::js_bridge::{
    click_element, player_mute_toggle, player_screenshot, player_seek, player_toggle, print_page,
    set_player_volume, sleep,
};
use crate::components::music_player::{parse_music_meta, use_music_player, MusicTrack};
use crate::components::toast::use_toast;
use crate::components::update_modal::{now_epoch_ms, stamp_last_check};
use crate::pages::LostAtSeaView;

const DEFAULT_MUSIC_COVER: Asset = asset!("/assets/music_cover_default.svg");

/// True for Android MediaStore-backed local item ids (`v_`, `a_`, `i_` + row id).
fn is_mediastore_media_id(id: &str) -> bool {
    let Some((prefix, rest)) = id.split_once('_') else {
        return false;
    };
    matches!(prefix, "v" | "a" | "i")
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
}

fn persist_gallery_favorites(favs: &[String]) {
    if let Ok(json_s) = serde_json::to_string(favs) {
        let _ = document::eval(&format!(
            "try {{ localStorage.setItem('fma_gallery_favs', {}); }} catch (_) {{}}",
            serde_json::to_string(&json_s).unwrap_or_else(|_| "\"[]\"".to_string())
        ));
    }
}

/// Merges Android MediaStore `IS_FAVORITE` flags into the localStorage-backed favourites list.
fn merge_media_store_favorites(
    gallery_favorites: &mut Signal<Vec<String>>,
    items: &[LocalFolderItem],
    favorite_supported: bool,
) {
    if !favorite_supported || items.is_empty() {
        return;
    }
    let mut changed = false;
    {
        let mut favs = gallery_favorites.write();
        for it in items {
            if !is_mediastore_media_id(&it.id) {
                continue;
            }
            if it.favorite {
                if !favs.contains(&it.id) {
                    favs.push(it.id.clone());
                    changed = true;
                }
            } else if let Some(pos) = favs.iter().position(|x| x == &it.id) {
                favs.remove(pos);
                changed = true;
            }
        }
        if changed {
            persist_gallery_favorites(&favs);
        }
    }
}

/// Pushes favourite toggles for MediaStore-backed items to Android (`IS_FAVORITE`).
fn sync_favorites_to_device(api: &ApiClient, ids: &[String], favorite: bool) {
    let targets: Vec<String> = ids
        .iter()
        .filter(|id| is_mediastore_media_id(id))
        .cloned()
        .collect();
    if targets.is_empty() {
        return;
    }
    let api = api.clone();
    spawn(async move {
        for id in targets {
            let _ = api.set_local_favorite(&id, favorite).await;
        }
    });
}

/// Best-effort MediaStore trash request fallback when raw filesystem delete is denied.
async fn fallback_trash_local_media(api: &ApiClient, ids: &[String]) -> Result<bool, String> {
    let targets: Vec<String> = ids
        .iter()
        .filter(|id| is_mediastore_media_id(id))
        .cloned()
        .collect();
    if targets.is_empty() {
        return Err(
            "File path unavailable - delete from File Manager to move to Trash.".to_string(),
        );
    }
    let res = api.trash_local_media(&targets).await?;
    if res.ok {
        Ok(res.confirmation_required)
    } else {
        Err(res
            .error
            .unwrap_or_else(|| "Could not move to Trash".to_string()))
    }
}

fn mediastore_id_for_name(
    name: &str,
    all_files: &[LocalFolderItem],
    folder_items: &[LocalFolderItem],
) -> Option<String> {
    all_files
        .iter()
        .chain(folder_items.iter())
        .find(|it| it.name == name)
        .map(|it| it.id.clone())
        .filter(|id| is_mediastore_media_id(id))
}

fn stop_active_streaming_session(
    api: &ApiClient,
    filename: &str,
    active_party: Signal<Option<PartyCreateResponse>>,
    normal_cast_info: Signal<Option<NormalStreamEnableResponse>>,
    projector_mode: Signal<bool>,
) {
    let party_opt = active_party.peek().clone();
    let norm_opt = normal_cast_info.peek().clone();
    let proj_on = *projector_mode.peek();
    let _ = document::eval(
        "if (window.__fastmojo_host_sync_cleanup) window.__fastmojo_host_sync_cleanup(); \
         if (window.__fastmojo_player && window.__fastmojo_player.resetBrightness) window.__fastmojo_player.resetBrightness();",
    );
    if party_opt.is_some() || norm_opt.is_some() || proj_on {
        let api = api.clone();
        let fn_c = filename.to_string();
        spawn(async move {
            if let Some(p) = party_opt {
                let _ = api
                    .control_party(
                        &p.party_id,
                        &p.host_secret,
                        "stop",
                        None,
                        None,
                        None,
                        None,
                        Some(false),
                        None,
                    )
                    .await;
            }
            if norm_opt.is_some() {
                let _ = api.disable_normal_stream(&fn_c).await;
            }
            if proj_on {
                let _ = api.set_projector_mode(false).await;
            }
        });
    }
}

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
    modified: Option<f64>,
    duration: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    codec: Option<String>,
    dpi: Option<u32>,
    bit_depth: Option<u32>,
    path: Option<String>,
}

fn play_item_from_display(entry: &DisplayItem) -> ActivePlayItem {
    ActivePlayItem {
        name: entry.name.clone(),
        url: entry.url.clone(),
        is_local: entry.is_local,
        size: Some(entry.size),
        modified: entry.modified,
        width: entry.width,
        height: entry.height,
        dpi: entry.dpi,
        bit_depth: entry.bit_depth,
        path: entry.path.clone(),
    }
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
    let nav_lf = use_navigator();
    let mut gallery_viewer_items = use_signal(Vec::<LocalFolderItem>::new);
    let mut gallery_viewer_index = use_signal(|| None::<usize>);
    let mut gallery_render_limit = use_signal(|| 200usize);
    let mut gallery_touch_start_x = use_signal(|| None::<f64>);
    let mut gallery_info_open = use_signal(|| false);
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
    let mut lf_prefs = use_signal(move || initial_lf_prefs.clone());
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
                ["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma"].contains(&ext.as_str());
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
                                .filter(|f| f.kind.to_lowercase() == norm)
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
                                                if (["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac"].includes(ext)) cat = "audio";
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
                !["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma"]
                    .contains(&ext.as_str())
            }) {
                MediaPlayerModal {
                    item: item.clone(),
                    playlist: ordered_names.clone(),
                    on_select: {
                        let api = api.clone();
                        let all_entries = all_entries.clone();
                        move |next_name: String| {
                            if let Some(target) = all_entries.iter().find(|e| e.name == next_name) {
                                active_player_item.set(Some(play_item_from_display(target)));
                            } else {
                                active_player_item.set(Some(ActivePlayItem {
                                    url: api.media_url(&next_name),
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
                        spawn(async move {
                            let _ = document::eval("if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') { window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_orientation', mode: 'portrait' })); }").await;
                        });
                    },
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
                                            Icon { kind: IconKind::MoreVertical, size: 18 }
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
                                                                onclick: move |_| gallery_render_limit.set(gallery_render_limit() + 200),
                                                                "Show more ({shown_count} / {total_aud})"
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
                                                                    onclick: move |_| gallery_render_limit.set(gallery_render_limit() + 200),
                                                                    "Show more ({shown_count} / {total_sorted_len})"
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
                                                            Icon { kind: IconKind::MoreVertical, size: 20 }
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
                                                                aria_label: "Open in player",
                                                                onclick: move |_| {
                                                                    let s_url = api_open_gv.local_stream_url(&cur_open_player.url);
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
                                                                    local_browser_open.set(false);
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

fn extract_local_stream_id(url: &str) -> Option<String> {
    let without_query = url.split('?').next().unwrap_or(url);
    let rest = without_query.split("/api/media/local-stream/").nth(1)?;
    let id = rest.split('/').next().unwrap_or("").trim();
    let is_desktop_hash =
        id.starts_with("f_") && id.len() == 18 && id[2..].bytes().all(|b| b.is_ascii_hexdigit());
    let is_android_id = (id.starts_with("v_") || id.starts_with("a_"))
        && id.len() > 2
        && id[2..].bytes().all(|b| b.is_ascii_digit());
    if is_desktop_hash || is_android_id {
        Some(id.to_string())
    } else {
        None
    }
}

fn is_web_playable_audio_codec(codec: &str) -> bool {
    matches!(
        codec.trim().to_ascii_uppercase().as_str(),
        "AAC" | "MP3" | "OPUS" | "VORBIS" | "FLAC" | "PCM_S16LE" | "PCM_F32LE"
    )
}

#[component]
fn MediaPlayerModal(
    item: ActivePlayItem,
    playlist: Vec<String>,
    on_select: EventHandler<String>,
    on_delete: EventHandler<String>,
    on_rename: EventHandler<(String, String)>,
    on_close: EventHandler<()>,
) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let nav = use_navigator();
    let filename = item.name.clone();
    let url = item.url.clone();
    let is_local = item.is_local;
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    let is_video =
        ["mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v"].contains(&ext.as_str());
    let is_audio =
        ["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma"].contains(&ext.as_str());
    let is_image =
        ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff"].contains(&ext.as_str());

    // Customizable gesture shortcuts (Settings -> Gesture Shortcuts)
    let gesture_prefs = use_signal(load_gesture_prefs);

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
    let loop_mode = use_signal(|| false);
    let mut is_muted = use_signal(|| false);
    let size_badge_text = item
        .size
        .map(format_file_size)
        .unwrap_or_else(|| "Local File".to_string());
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
    let mut sub_bg_opacity = use_signal(|| 0_i32); // 0 to 100% (default transparent)
    let mut sub_outline = use_signal(|| "shadow".to_string()); // "shadow", "outline", "glow", "none"
    let mut sub_weight = use_signal(|| "bold".to_string()); // "normal", "bold"

    // Drawers / Panels: "subtitles", "audio_eq", "shortcuts", "info", "share", "queue", "details", "trim"
    let mut drawer = use_signal(|| None::<&'static str>);

    // Lossless Clip Trim State
    let mut trim_start = use_signal(|| 0.0_f64);
    let mut trim_end = use_signal(|| 10.0_f64);
    let mut trim_name = use_signal(String::new);
    let mut trim_busy = use_signal(|| false);
    let mut trim_result = use_signal(|| None::<String>);

    // Multi-Audio & Built-In Subtitle Track State
    let mut audio_tracks = use_signal(Vec::<MediaAudioTrack>::new);
    let mut embedded_subtitles = use_signal(Vec::<MediaSubtitleTrack>::new);
    let mut selected_audio_track = use_signal(|| None::<usize>);
    let mut selected_sub_track = use_signal(|| None::<usize>);
    let mut html5_audio_tracks_mode = use_signal(|| false);
    let mut alt_start_sec = use_signal(|| 0.0_f64);
    let mut alt_audio_failed = use_signal(|| false);
    let mut alt_stream_nonce = use_signal(|| 0_u64);
    let mut resume_time_after_switch = use_signal(|| None::<f64>);

    // MX-Style Simplified Player HUD & Custom Seekbar State
    let mut quick_strip_open = use_signal(|| false);
    let mut sub_settings_open = use_signal(|| false);
    let mut sub_custom_open = use_signal(|| false);
    let mut sub_visible = use_signal(|| true);
    let mut audio_only_mode = use_signal(|| false);
    let fav_key_init = extract_local_stream_id(&url).unwrap_or_else(|| filename.clone());
    let mut vid_fav = use_signal(|| false);
    {
        let fk = fav_key_init.clone();
        use_effect(move || {
            let fk_c = fk.clone();
            spawn(async move {
                let fk_j = serde_json::to_string(&fk_c).unwrap_or_else(|_| "\"\"".to_string());
                let mut ev = document::eval(&format!(
                    "try {{ const l = JSON.parse(localStorage.getItem('fma_gallery_favs') || '[]'); dioxus.send(Array.isArray(l) && l.includes({fk_j})); }} catch (_) {{ dioxus.send(false); }}"
                ));
                if let Ok(is_f) = ev.recv::<bool>().await {
                    vid_fav.set(is_f);
                }
            });
        });
    }
    let mut seek_theme = use_signal(|| "circle".to_string()); // "circle", "bar", "f1", "bus", "custom"
    let mut seek_custom_src = use_signal(|| "🚀".to_string());
    let mut seek_custom_is_img = use_signal(|| false);
    let mut aspect_frame_url = use_signal(String::new);

    use_effect(move || {
        if drawer() == Some("aspect") {
            spawn(async move {
                let mut ev = document::eval(
                    "try {
                        const v = document.querySelector('.player-video');
                        if (v && v.videoWidth > 0 && v.videoHeight > 0) {
                            const c = document.createElement('canvas');
                            c.width = 320;
                            c.height = Math.max(90, Math.round(320 * v.videoHeight / v.videoWidth));
                            const ctx = c.getContext('2d');
                            ctx.drawImage(v, 0, 0, c.width, c.height);
                            dioxus.send(c.toDataURL('image/jpeg', 0.75));
                        } else {
                            dioxus.send('');
                        }
                    } catch (_) {
                        dioxus.send('');
                    }",
                );
                if let Ok(frame) = ev.recv::<String>().await {
                    aspect_frame_url.set(frame);
                }
            });
        }
    });

    // Image Viewer & Inspector State
    let mut zoom = use_signal(|| 1.0_f64);
    let mut photo_edit_open = use_signal(|| false);
    let mut photo_filter = use_signal(|| "none"); // "none", "vivid", "mono", "warm"
    let mut photo_slideshow = use_signal(|| false);
    let mut photo_dims = use_signal(|| {
        if let (Some(w), Some(h)) = (item.width, item.height) {
            format!("{w} × {h}")
        } else {
            "— × —".to_string()
        }
    });
    let mut photo_date_str = use_signal(|| "—".to_string());
    let mut photo_time_str = use_signal(String::new);
    let mut renaming_info = use_signal(|| false);
    let mut rename_draft = use_signal(|| filename.clone());
    let mut confirm_delete = use_signal(|| false);
    let mut share_feedback = use_signal(|| None::<String>);

    // Streaming Error -> Lost at Sea Fallback + Wireless Cast + Movie Party + Projector Mode
    let mut media_error = use_signal(|| None::<String>);
    let mut normal_cast_info = use_signal(|| None::<NormalStreamEnableResponse>);
    let mut normal_cast_busy = use_signal(|| false);
    let mut active_party = use_signal(|| None::<PartyCreateResponse>);
    let mut party_auth_mode = use_signal(|| "qr".to_string());
    let mut party_join_rem = use_signal(|| 300_i64);
    let mut party_viewers = use_signal(|| 0_usize);
    let mut party_busy = use_signal(|| false);
    let mut projector_mode = use_signal(|| false);

    // Sync inspector fields whenever active item updates
    let mod_stamp_sec = item.modified;
    let init_dims = if let (Some(w), Some(h)) = (item.width, item.height) {
        Some(format!("{w} × {h}"))
    } else {
        None
    };
    let item_name_sync = filename.clone();
    let item_url_sync = url.clone();
    let api_tracks = api.clone();
    use_effect(use_reactive(
        (&item_name_sync, &mod_stamp_sec, &item_url_sync),
        move |(cur_name, mod_sec, cur_url)| {
            rename_draft.set(cur_name.clone());
            renaming_info.set(false);
            confirm_delete.set(false);
            share_feedback.set(None);
            media_error.set(None);
            normal_cast_info.set(None);
            active_party.set(None);
            projector_mode.set(false);
            audio_tracks.set(Vec::new());
            embedded_subtitles.set(Vec::new());
            selected_audio_track.set(None);
            selected_sub_track.set(None);
            html5_audio_tracks_mode.set(false);
            alt_start_sec.set(0.0);
            alt_audio_failed.set(false);
            let local_stream_id = if is_local {
                extract_local_stream_id(&cur_url)
            } else {
                None
            };
            if is_video && (!is_local || local_stream_id.is_some()) {
                let api = api_tracks.clone();
                let track_file = cur_name.clone();
                spawn(async move {
                    let tracks_res = if let Some(lid) = local_stream_id {
                        api.get_local_media_tracks_and_subs(&lid).await
                    } else {
                        api.get_media_tracks_and_subs(&track_file).await
                    };
                    if let Ok(bundle) = tracks_res {
                        if !bundle.tracks.is_empty() {
                            html5_audio_tracks_mode.set(false);
                            selected_audio_track.set(Some(bundle.tracks[0].audio_index));
                        }
                        audio_tracks.set(bundle.tracks);
                        embedded_subtitles.set(bundle.subtitles);
                    }
                });
            }
            if let Some(d) = init_dims.clone() {
                photo_dims.set(d);
            }
            if let Some(sec) = mod_sec {
                let mut date_sig = photo_date_str;
                let mut time_sig = photo_time_str;
                spawn(async move {
                    let mut ev = document::eval(&format!(
                    "let d = new Date({sec} * 1000);
                     if (!isNaN(d.getTime())) {{
                         let dateStr = d.toLocaleDateString(undefined, {{ day: 'numeric', month: 'long', year: 'numeric' }});
                         let timeStr = d.toLocaleTimeString(undefined, {{ hour: '2-digit', minute: '2-digit', hour12: false }});
                         dioxus.send(dateStr + '\\n' + timeStr);
                     }}"
                ));
                    if let Ok(res) = ev.recv::<String>().await {
                        let mut sp = res.splitn(2, '\n');
                        date_sig.set(sp.next().unwrap_or("—").to_string());
                        time_sig.set(sp.next().unwrap_or("").to_string());
                    }
                });
            } else {
                photo_date_str.set("Session file".to_string());
                photo_time_str.set(String::new());
            }
        },
    ));

    use_effect(move || match drawer() {
        Some("info") => {
            spawn(async move {
                let _ = document::eval(
                    "if (window.__fastmojo_motion) window.__fastmojo_motion.springDrawerRight();",
                );
            });
        }
        Some("share") => {
            spawn(async move {
                let _ = document::eval(
                    "if (window.__fastmojo_motion) window.__fastmojo_motion.springShareModal();",
                );
            });
        }
        _ => {}
    });

    // Synchronize `<audio id="theatre-alt-audio">` and `<video>` mute/volume state AFTER Dioxus commits DOM updates
    let url_for_audio_sync = url.clone();
    use_effect(move || {
        if !is_video {
            return;
        }
        let tracks_snap = audio_tracks.read();
        let cur_idx = selected_audio_track();
        let selected_meta =
            cur_idx.and_then(|idx| tracks_snap.iter().find(|t| t.audio_index == idx));
        let has_source = !is_local || extract_local_stream_id(&url_for_audio_sync).is_some();
        let needs_alt = !html5_audio_tracks_mode()
            && !alt_audio_failed()
            && has_source
            && match (cur_idx, selected_meta) {
                (Some(idx), Some(meta)) => idx > 0 || !is_web_playable_audio_codec(&meta.codec),
                (Some(idx), None) => idx > 0,
                (None, _) => false,
            };
        let muted_flag = is_muted();
        let vol_pct = volume();
        let start_s = alt_start_sec();
        let _nonce = alt_stream_nonce();
        spawn(async move {
            let _ = document::eval(&format!(
                "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) \
                 window.__fastmojo_player.syncAltAudio({needs_alt}, {muted_flag}, {vol_pct}, {start_s:.3});"
            ));
        });
    });

    let mut queue = use_signal(|| playlist.clone());
    let mut repeat_mode = use_signal(|| "off".to_string());
    let mut is_shuffle = use_signal(|| false);
    let mut dragged_index = use_signal(|| None::<usize>);

    let current_idx = queue.read().iter().position(|n| n == &filename);
    let prev_name = current_idx
        .and_then(|idx| idx.checked_sub(1))
        .and_then(|idx| queue.read().get(idx).cloned());
    let next_name = current_idx.and_then(|idx| queue.read().get(idx + 1).cloned());

    // Initialize Web Audio Engine (Gain 200%, DelayNode, BiquadFilter 5-Band EQ) on mount
    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                r#"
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
                        let clamped = Math.max(0, Math.min(200, Math.round(percent)));
                        window.__fma_volume = clamped;
                        let gainVal = clamped / 100.0;
                        let alt = document.getElementById('theatre-alt-audio');
                        if (window.__fma_has_alt && alt && alt.getAttribute('src')) {
                            alt.volume = Math.min(1.0, gainVal);
                            if (this.gainNode) this.gainNode.gain.value = 0;
                        } else if (this.gainNode) {
                            this.gainNode.gain.value = gainVal;
                        } else {
                            let v = document.querySelector('.player-video');
                            if (v) v.volume = Math.min(1.0, gainVal);
                        }
                    },
                    syncAltAudio: function(hasAlt, uiMuted, volPct, startSec) {
                        let v = document.querySelector('.player-video');
                        let alt = document.getElementById('theatre-alt-audio');
                        window.__fma_has_alt = !!hasAlt;
                        if (typeof startSec === 'number' && isFinite(startSec)) {
                            window.__fma_alt_start_sec = Math.max(0, startSec);
                        }
                        if (!v) return;
                        this.init();
                        if (this.audioCtx && this.audioCtx.state === 'suspended') {
                            this.audioCtx.resume().catch(function(){});
                        }
                        if (hasAlt && alt && alt.getAttribute('src')) {
                            v.muted = true;
                            if (this.gainNode) this.gainNode.gain.value = 0;
                            alt.muted = !!uiMuted;
                            alt.playbackRate = v.playbackRate || 1.0;
                            alt.volume = Math.min(1.0, Math.max(0, Math.min(200, volPct || 100)) / 100.0);
                            let base = window.__fma_alt_start_sec || 0;
                            let relTarget = Math.max(0, (v.currentTime || 0) - base);
                            if (alt.readyState >= 1 && isFinite(relTarget) && Math.abs((alt.currentTime || 0) - relTarget) > 0.45) {
                                try {
                                    if (alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                        alt.currentTime = relTarget;
                                    }
                                } catch (_) {}
                            }
                            if (!v.paused) alt.play().catch(function(){});
                            else alt.pause();
                        } else {
                            if (alt) {
                                try { alt.pause(); alt.removeAttribute('src'); } catch (_) {}
                            }
                            v.muted = !!uiMuted;
                            this.setVolume(volPct || 100);
                        }
                    },
                    gestureHudTimer: null,
                    showGestureHud: function(label) {
                        let el = document.getElementById('theatre-gesture-hud');
                        if (!el) return;
                        el.textContent = label;
                        el.classList.add('is-visible');
                        clearTimeout(this.gestureHudTimer);
                        this.gestureHudTimer = setTimeout(function() {
                            el.classList.remove('is-visible');
                        }, 750);
                    },
                    setBrightness: function(norm) {
                        let b = Math.max(0.05, Math.min(1.0, norm));
                        window.__fma_brightness = b;
                        if (window.FastMojoNative) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_brightness', value: b }));
                            } catch (_) {}
                        } else {
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.style.setProperty('--fma-brightness', String((0.35 + b * 0.95).toFixed(3)));
                        }
                    },
                    resetBrightness: function() {
                        window.__fma_brightness = 0.75;
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) r.style.removeProperty('--fma-brightness');
                        if (window.FastMojoNative) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_brightness', value: -1 }));
                            } catch (_) {}
                        }
                    },
                    bindGestures: function() {
                        let self = this;
                        let stage = document.querySelector('.theatre-video-stage');
                        if (!stage || stage.dataset.gesturesBound === '1') return;
                        stage.dataset.gesturesBound = '1';
                        stage.style.touchAction = 'none';
                        let vInit = document.querySelector('.player-video');
                        if (vInit) vInit.style.touchAction = 'none';
                        if (typeof window.__fma_volume !== 'number') window.__fma_volume = 100;
                        if (typeof window.__fma_brightness !== 'number') window.__fma_brightness = 0.75;
                        let activeId = null;
                        let startX = 0, startY = 0, startVol = 100, startBright = 0.75, startTime = 0, startDur = 0;
                        let lastX = 0, lastY = 0;
                        let pendingSeekTime = null;
                        let stageRect = null;
                        let dragMode = null;
                        let fmtSeek = function(sec) {
                            sec = Math.max(0, Math.floor(sec || 0));
                            let m = Math.floor(sec / 60), s = sec % 60;
                            return m + ':' + (s < 10 ? '0' : '') + s;
                        };
                        let readGesturePrefs = function() {
                            let defaults = {
                                gallery_swipe: 'next_prev',
                                gallery_double_tap: 'favorite',
                                video_swipe_h: 'next_prev',
                                video_swipe_v: 'volume_brightness',
                                video_double_tap: 'fullscreen'
                            };
                            let pick = function(v, allowed, fb) {
                                return allowed.indexOf(v) >= 0 ? v : fb;
                            };
                            try {
                                let raw = localStorage.getItem('fma_gesture_prefs');
                                if (!raw) return defaults;
                                let p = JSON.parse(raw) || {};
                                return {
                                    gallery_swipe: pick(p.gallery_swipe, ['next_prev', 'off'], defaults.gallery_swipe),
                                    gallery_double_tap: pick(p.gallery_double_tap, ['favorite', 'controls', 'off'], defaults.gallery_double_tap),
                                    video_swipe_h: pick(p.video_swipe_h, ['next_prev', 'seek', 'off'], defaults.video_swipe_h),
                                    video_swipe_v: pick(p.video_swipe_v, ['volume_brightness', 'volume', 'brightness', 'off'], defaults.video_swipe_v),
                                    video_double_tap: pick(p.video_double_tap, ['fullscreen', 'play_pause', 'seek', 'off'], defaults.video_double_tap)
                                };
                            } catch (_) {
                                return defaults;
                            }
                        };
                        let shouldIgnore = function(target) {
                            if (!target || !target.closest) return false;
                            return !!target.closest('button, input, a, select, label, .mx-top-bar, .mx-quick-strip, .mx-bottom-bar, .player-drawer-backdrop, .projector-silent-overlay, .theatre-scrubber-bar');
                        };
                        let beginGesture = function(id, x, y, target) {
                            let root = document.getElementById('fastmojo-theatre-root');
                            if (root && root.classList.contains('is-locked')) return false;
                            if (shouldIgnore(target)) return false;
                            let v = document.querySelector('.player-video');
                            activeId = id;
                            startX = x;
                            startY = y;
                            lastX = x;
                            lastY = y;
                            stageRect = stage.getBoundingClientRect();
                            startVol = typeof window.__fma_volume === 'number' ? window.__fma_volume : 100;
                            startBright = typeof window.__fma_brightness === 'number' ? window.__fma_brightness : 0.75;
                            startTime = v ? (v.currentTime || 0) : 0;
                            startDur = v && isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                            pendingSeekTime = null;
                            dragMode = null;
                            return true;
                        };
                        let moveGesture = function(id, x, y, ev) {
                            if (activeId === null || id !== activeId || !stageRect) return;
                            lastX = x;
                            lastY = y;
                            let dx = x - startX;
                            let dy = y - startY;
                            let prefs = readGesturePrefs();
                            if (!dragMode) {
                                if (Math.abs(dx) > 10 && Math.abs(dx) >= Math.abs(dy)) {
                                    if (prefs.video_swipe_h === 'off') return;
                                    dragMode = 'seek';
                                } else if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) {
                                    if (prefs.video_swipe_v === 'off') return;
                                    let relX = (startX - stageRect.left) / Math.max(1, stageRect.width);
                                    if (prefs.video_swipe_v === 'volume') {
                                        dragMode = 'volume';
                                    } else if (prefs.video_swipe_v === 'brightness') {
                                        dragMode = 'brightness';
                                    } else {
                                        dragMode = relX >= 0.5 ? 'volume' : 'brightness';
                                    }
                                }
                            }
                            if (!dragMode) return;
                            if (ev && ev.cancelable) ev.preventDefault();
                            if (dragMode === 'seek') {
                                if (prefs.video_swipe_h === 'seek') {
                                    let span = Math.min(120, Math.max(30, startDur || 120));
                                    let delta = Math.round((dx / Math.max(1, stageRect.width)) * span);
                                    let target = Math.max(0, startTime + delta);
                                    if (startDur > 0) target = Math.min(startDur, target);
                                    self.showGestureHud((delta >= 0 ? '+' : '') + delta + 's (' + fmtSeek(target) + ')');
                                } else if (dx < -45) {
                                    let nxt = document.getElementById('theatre-next-btn');
                                    self.showGestureHud(nxt ? 'Next video »' : 'Last video');
                                } else if (dx > 45) {
                                    let prv = document.getElementById('theatre-prev-btn');
                                    self.showGestureHud(prv ? '« Previous video' : 'First video');
                                }
                            } else if (dragMode === 'volume') {
                                let deltaRatio = -dy / Math.max(120, stageRect.height);
                                let nextVol = Math.max(0, Math.min(200, Math.round(startVol + deltaRatio * 200)));
                                self.setVolume(nextVol);
                                self.showGestureHud('Volume ' + nextVol + '%');
                            } else {
                                let deltaRatio = -dy / Math.max(120, stageRect.height);
                                let nextBright = Math.max(0.05, Math.min(1.0, startBright + deltaRatio));
                                self.setBrightness(nextBright);
                                self.showGestureHud('Brightness ' + Math.round(nextBright * 100) + '%');
                            }
                        };
                        let finishGesture = function(id, tapX) {
                            if (activeId === null || id !== activeId) return;
                            let wasDrag = dragMode !== null;
                            let wasMode = dragMode;
                            let seekCommit = pendingSeekTime;
                            let rect = stageRect;
                            let x = typeof tapX === 'number' ? tapX : lastX;
                            activeId = null;
                            dragMode = null;
                            pendingSeekTime = null;
                            stageRect = null;
                            if (wasDrag) {
                                if (wasMode === 'seek') {
                                    let dxFinal = x - startX;
                                    let prefs = readGesturePrefs();
                                    if (prefs.video_swipe_h === 'seek') {
                                        let v = document.querySelector('.player-video');
                                        if (v) {
                                            let baseDur = startDur || (isFinite(v.duration) && v.duration > 0 ? v.duration : 0);
                                            let span = Math.min(120, Math.max(30, baseDur || 120));
                                            let delta = Math.round((dxFinal / Math.max(1, rect ? rect.width : 300)) * span);
                                            let target = Math.max(0, startTime + delta);
                                            if (baseDur > 0) target = Math.min(baseDur, target);
                                            v.currentTime = target;
                                            self.syncScrubberUi(target, v.duration || 0);
                                            self.showGestureHud((delta >= 0 ? '+' : '') + delta + 's');
                                        }
                                    } else if (prefs.video_swipe_h === 'next_prev') {
                                        if (dxFinal < -45) {
                                            let nxt = document.getElementById('theatre-next-btn');
                                            if (nxt) nxt.click();
                                        } else if (dxFinal > 45) {
                                            let prv = document.getElementById('theatre-prev-btn');
                                            if (prv) prv.click();
                                        }
                                    }
                                }
                                return;
                            }
                            if (!rect) return;
                            let root = document.getElementById('fastmojo-theatre-root');
                            if (root && root.classList.contains('is-locked')) return;
                            let v = document.querySelector('.player-video');
                            if (!v) return;
                            let relX = (x - rect.left) / Math.max(1, rect.width);
                            if (relX < 0.33) {
                                let t = Math.max(0, (v.currentTime || 0) - 10);
                                v.currentTime = t;
                                self.syncScrubberUi(t, v.duration || 0);
                                self.showGestureHud('« 10s');
                            } else if (relX > 0.67) {
                                let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : (v.currentTime || 0) + 10;
                                let t = Math.min(dur, (v.currentTime || 0) + 10);
                                v.currentTime = t;
                                self.syncScrubberUi(t, v.duration || 0);
                                self.showGestureHud('10s »');
                            } else {
                                if (v.paused) {
                                    v.play().catch(function(){});
                                    self.showGestureHud('Playing');
                                } else {
                                    v.pause();
                                    self.showGestureHud('Paused');
                                }
                            }
                        };
                        let cancelGesture = function(id) {
                            if (activeId !== null && id === activeId) {
                                activeId = null;
                                dragMode = null;
                                pendingSeekTime = null;
                                stageRect = null;
                            }
                        };
                        // Dedicated touch events (passive: false) prevent Android WebView from hijacking horizontal swipe.
                        stage.addEventListener('touchstart', function(ev) {
                            if (!ev.touches || ev.touches.length !== 1) return;
                            let t = ev.touches[0];
                            if (beginGesture('t' + t.identifier, t.clientX, t.clientY, ev.target) && ev.cancelable) {
                                ev.preventDefault();
                            }
                        }, { passive: false });
                        stage.addEventListener('touchmove', function(ev) {
                            if (!ev.touches || ev.touches.length !== 1) return;
                            let t = ev.touches[0];
                            moveGesture('t' + t.identifier, t.clientX, t.clientY, ev);
                        }, { passive: false });
                        stage.addEventListener('touchend', function(ev) {
                            let t = ev.changedTouches && ev.changedTouches[0];
                            if (!t) return;
                            if (dragMode !== null && ev.cancelable) ev.preventDefault();
                            finishGesture('t' + t.identifier, t.clientX);
                        }, { passive: false });
                        stage.addEventListener('touchcancel', function(ev) {
                            let t = ev.changedTouches && ev.changedTouches[0];
                            if (t) cancelGesture('t' + t.identifier);
                        }, { passive: true });
                        // Pointer events for mouse / pen (skip touch so Android never double-fires).
                        stage.addEventListener('pointerdown', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            if (ev.button !== 0 && ev.pointerType === 'mouse') return;
                            if (!beginGesture(ev.pointerId, ev.clientX, ev.clientY, ev.target)) return;
                            if (stage.setPointerCapture && ev.pointerId !== undefined) {
                                try { stage.setPointerCapture(ev.pointerId); } catch (_) {}
                            }
                        });
                        stage.addEventListener('pointermove', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            moveGesture(ev.pointerId, ev.clientX, ev.clientY, ev);
                        });
                        stage.addEventListener('pointerup', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            if (stage.releasePointerCapture && ev.pointerId !== undefined) {
                                try { stage.releasePointerCapture(ev.pointerId); } catch (_) {}
                            }
                            finishGesture(ev.pointerId, ev.clientX);
                        });
                        stage.addEventListener('pointercancel', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            cancelGesture(ev.pointerId);
                        });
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
                        style.innerHTML = 'video::cue { font-size: ' + size + 'px !important; color: ' + color + ' !important; background-color: rgba(0, 0, 0, ' + alpha + ') !important; text-shadow: ' + shadowCss + ' !important; font-weight: ' + fontWeight + ' !important; font-family: "Roboto Medium", Roboto, "Segoe UI", sans-serif !important; line-height: 1.35 !important; } video.player-video::-webkit-media-text-track-container { transform: translateY(-56px) !important; transition: transform 200ms ease !important; } .player-theatre-root:not(.hud-hidden) video.player-video::-webkit-media-text-track-container { transform: translateY(-96px) !important; }';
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
                    },
                    fmtTime: function(sec) {
                        sec = Math.max(0, Math.floor(sec || 0));
                        let h = Math.floor(sec / 3600);
                        let m = Math.floor((sec % 3600) / 60);
                        let s = sec % 60;
                        let p = function(n) { return (n < 10 ? '0' : '') + n; };
                        return h > 0 ? (h + ':' + p(m) + ':' + p(s)) : (p(m) + ':' + p(s));
                    },
                    syncScrubberUi: function(cur, dur) {
                        let fill = document.getElementById('theatre-progress-fill');
                        let thumb = document.getElementById('theatre-scrubber-thumb');
                        let curTxt = document.getElementById('theatre-cur-time');
                        let remTxt = document.getElementById('theatre-rem-time');
                        let validDur = (isFinite(dur) && dur > 0) ? dur : 0;
                        let pct = validDur > 0 ? Math.max(0, Math.min(100, (cur / validDur) * 100)) : 0;
                        if (fill) fill.style.width = pct + '%';
                        if (thumb) thumb.style.left = pct + '%';
                        if (curTxt) curTxt.innerText = this.fmtTime(cur);
                        if (remTxt) remTxt.innerText = '-' + this.fmtTime(Math.max(0, validDur - cur));
                    },
                    seekAtClientX: function(clientX) {
                        let v = document.querySelector('.player-video');
                        let t = document.getElementById('theatre-track-wrapper');
                        if (!v || !t) return;
                        let rect = t.getBoundingClientRect();
                        if (!rect.width) return;
                        let pct = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
                        let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                        if (dur > 0) {
                            let target = pct * dur;
                            v.currentTime = target;
                            this.syncScrubberUi(target, dur);
                        }
                    },
                    bindScrubber: function() {
                        let self = this;
                        let t = document.getElementById('theatre-track-wrapper');
                        if (!t || t.dataset.seekBound === '1') return;
                        t.dataset.seekBound = '1';
                        let dragging = false;
                        t.addEventListener('pointerdown', function(ev) {
                            if (ev.button !== 0 && ev.pointerType === 'mouse') return;
                            ev.stopPropagation();
                            dragging = true;
                            if (t.setPointerCapture && ev.pointerId !== undefined) {
                                try { t.setPointerCapture(ev.pointerId); } catch (_) {}
                            }
                            self.seekAtClientX(ev.clientX);
                        });
                        t.addEventListener('pointermove', function(ev) {
                            if (!dragging) return;
                            ev.stopPropagation();
                            self.seekAtClientX(ev.clientX);
                        });
                        let endDrag = function(ev) {
                            if (!dragging) return;
                            dragging = false;
                            if (t.releasePointerCapture && ev.pointerId !== undefined) {
                                try { t.releasePointerCapture(ev.pointerId); } catch (_) {}
                            }
                        };
                        t.addEventListener('pointerup', endDrag);
                        t.addEventListener('pointercancel', endDrag);
                    },
                    bindVideo: function() {
                        let self = this;
                        let v = document.querySelector('.player-video');
                        if (!v) return;
                        this.init();
                        let updateMeta = function() {
                            if (v.videoWidth && v.videoHeight) {
                                let resBadge = document.getElementById('theatre-live-resolution');
                                if (resBadge) {
                                    resBadge.innerText = v.videoWidth + ' × ' + v.videoHeight;
                                    resBadge.style.display = 'inline-flex';
                                }
                            }
                            self.updateMetaBadge();
                            self.syncScrubberUi(v.currentTime || 0, v.duration || 0);
                        };
                        v.onloadedmetadata = updateMeta;
                        if (v.readyState >= 1) updateMeta();
                        v.ontimeupdate = function() {
                            self.syncScrubberUi(v.currentTime || 0, v.duration || 0);
                            if (v.videoWidth && v.videoHeight) updateMeta();
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src') && !alt.paused) {
                                let base = window.__fma_alt_start_sec || 0;
                                let relTarget = Math.max(0, (v.currentTime || 0) - base);
                                if (Math.abs((alt.currentTime || 0) - relTarget) > 0.45 && alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                    try { alt.currentTime = relTarget; } catch (_) {}
                                }
                            }
                        };
                        v.onplay = function() {
                            let btn = document.getElementById('theatre-play-btn');
                            if (btn) btn.classList.add('is-playing');
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.classList.remove('hud-hidden');
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src')) {
                                alt.playbackRate = v.playbackRate || 1.0;
                                alt.play().catch(function(){});
                            }
                        };
                        v.onpause = function() {
                            let btn = document.getElementById('theatre-play-btn');
                            if (btn) btn.classList.remove('is-playing');
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.classList.remove('hud-hidden');
                            let alt = document.getElementById('theatre-alt-audio');
                            if (alt) alt.pause();
                        };
                        v.onseeked = function() {
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src') && isFinite(v.currentTime)) {
                                let base = window.__fma_alt_start_sec || 0;
                                let relTarget = Math.max(0, (v.currentTime || 0) - base);
                                if (v.currentTime >= base && alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                    try { alt.currentTime = relTarget; } catch (_) {}
                                }
                            }
                        };
                        v.onratechange = function() {
                            let alt = document.getElementById('theatre-alt-audio');
                            if (alt) alt.playbackRate = v.playbackRate || 1.0;
                        };
                        if (v.readyState >= 1) updateMeta();
                        this.bindScrubber();
                        this.bindGestures();
                    }
                };
                window.__fastmojo_player.bindVideo();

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
            "#,
            );
        });
    });

    // Helper filters string based on Night Mode and HW+ mode
    let filter_style = if night_mode() {
        "sepia(28%) brightness(85%) contrast(92%) brightness(var(--fma-brightness, 1))"
    } else if hw_mode() == "HW+" {
        "contrast(108%) saturate(106%) brightness(102%) brightness(var(--fma-brightness, 1))"
    } else {
        "brightness(var(--fma-brightness, 1))"
    };

    let transform_style = format!(
        "rotate({}deg) scaleX({})",
        rotation(),
        if mirror_mode() { -1 } else { 1 }
    );

    let (video_object_fit, video_aspect_style) = match aspect_ratio().as_str() {
        "cover" => ("cover", "width: 100%; height: 100%;"),
        "1.43" => (
            "fill",
            "aspect-ratio: 1.43 / 1; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "1.90" => (
            "cover",
            "aspect-ratio: 1.9 / 1; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "16:9" => (
            "fill",
            "aspect-ratio: 16 / 9; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "4:3" => (
            "fill",
            "aspect-ratio: 4 / 3; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "21:9" => (
            "fill",
            "aspect-ratio: 21 / 9; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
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
        "font-family: 'Roboto Medium', Roboto, 'Segoe UI', sans-serif; font-size: {}px; color: {}; background-color: rgba(0, 0, 0, {:.2}); text-shadow: {}; font-weight: {};",
        sub_size(), sub_color(), bg_alpha, preview_shadow, weight_val
    );

    let apply_sub_style = move |size: i32,
                                color: String,
                                opacity: i32,
                                outline: String,
                                weight: String| {
        spawn(async move {
            let _ = document::eval(&format!(
                "if (window.__fastmojo_player && window.__fastmojo_player.updateSubStyle) window.__fastmojo_player.updateSubStyle({size}, '{color}', {opacity}, '{outline}', '{weight}');"
            ));
        });
    };

    let key_prev = prev_name.clone();
    let key_next = next_name.clone();
    let slideshow_next = next_name.clone();

    // Sync Host Play / Pause / Seek / Rate -> Movie Party backend via JS event listeners
    use_effect(move || {
        let Some(party) = active_party.read().clone() else {
            let _ = document::eval("if (window.__fastmojo_host_sync_cleanup) { window.__fastmojo_host_sync_cleanup(); }");
            return;
        };
        let pid = party.party_id.clone();
        let hsec = party.host_secret.clone();
        spawn(async move {
            let _ = document::eval(&format!(
                r#"(function() {{
                    if (window.__fastmojo_host_sync_cleanup) window.__fastmojo_host_sync_cleanup();
                    const v = document.querySelector('.player-video');
                    if (!v) return;
                    const url = '/api/party/' + encodeURIComponent({pid:?}) + '/control';
                    const hsec = {hsec:?};
                    let lastSentAt = 0;
                    function pushSync(action, force) {{
                        const now = Date.now();
                        if (!force && now - lastSentAt < 650) return;
                        lastSentAt = now;
                        fetch(url, {{
                            method: 'POST',
                            headers: {{ 'Content-Type': 'application/json' }},
                            body: JSON.stringify({{
                                host_secret: hsec,
                                action: action,
                                position_sec: isFinite(v.currentTime) ? v.currentTime : 0,
                                playback_rate: v.playbackRate || 1.0,
                                duration_sec: isFinite(v.duration) ? v.duration : 0
                            }})
                        }}).catch(function(){{}});
                    }}
                    const onPlay = function() {{ pushSync('play', true); }};
                    const onPause = function() {{ pushSync('pause', true); }};
                    const onSeeked = function() {{ pushSync(v.paused ? 'pause' : 'play', true); }};
                    const onRate = function() {{ pushSync(v.paused ? 'pause' : 'play', true); }};
                    v.addEventListener('play', onPlay);
                    v.addEventListener('pause', onPause);
                    v.addEventListener('seeked', onSeeked);
                    v.addEventListener('ratechange', onRate);
                    const iv = setInterval(function() {{ pushSync(v.paused ? 'pause' : 'play', false); }}, 4000);
                    pushSync(v.paused ? 'pause' : 'play', true);
                    window.__fastmojo_host_sync_cleanup = function() {{
                        clearInterval(iv);
                        v.removeEventListener('play', onPlay);
                        v.removeEventListener('pause', onPause);
                        v.removeEventListener('seeked', onSeeked);
                        v.removeEventListener('ratechange', onRate);
                    }};
                }})();"#
            ));
        });
    });

    // Periodic countdown + viewer counter for active Movie Party
    {
        let api_poll = api.clone();
        use_effect(move || {
            let Some(party) = active_party.read().clone() else {
                return;
            };
            let api = api_poll.clone();
            let pid = party.party_id.clone();
            let hsec = party.host_secret.clone();
            spawn(async move {
                loop {
                    sleep(1000).await;
                    if active_party.peek().is_none() {
                        break;
                    }
                    let cur = party_join_rem();
                    if cur > 0 {
                        party_join_rem.set(cur - 1);
                    }
                    if cur % 4 == 0 {
                        if let Ok(st) = api.get_party_state(&pid, Some(&hsec)).await {
                            party_viewers.set(st.viewer_count);
                            party_join_rem.set(st.expires_in_sec);
                            if st.stopped {
                                active_party.set(None);
                                break;
                            }
                        }
                    }
                }
            });
        });
    }

    if let Some(err_txt) = media_error.read().clone() {
        let retry_fn = filename.clone();
        return rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                path_hint: retry_fn,
                subtitle: err_txt,
                cta_label: "Retry Stream".to_string(),
                on_cta: move |_| {
                    media_error.set(None);
                },
                secondary_label: Some("Back to Media".to_string()),
                on_secondary: move |_| {
                    media_error.set(None);
                    on_close.call(());
                },
            }
        };
    }

    let api_esc = api.clone();
    let fn_esc = filename.clone();
    let api_back = api.clone();
    let fn_back = filename.clone();

    rsx! {
        div {
            class: "media-player-overlay",
            tabindex: 0,
            onkeydown: move |e| {
                if renaming_info() {
                    if e.key() == Key::Escape {
                        renaming_info.set(false);
                    }
                    return;
                }
                if screen_locked() {
                    // When locked, only unlock shortcut (K or Esc) works
                    if e.key() == Key::Character("k".to_string()) || e.key() == Key::Character("K".to_string()) {
                        screen_locked.set(false);
                    }
                    return;
                }
                match e.key() {
                    Key::Escape => {
                        if confirm_delete() {
                            confirm_delete.set(false);
                        } else if drawer.read().is_some() {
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
                            let api_e = api_esc.clone();
                            let fn_e = fn_esc.clone();
                            spawn(async move {
                                let mut eval = document::eval(
                                    "if (document.fullscreenElement) { document.exitFullscreen(); return true; } return false;"
                                );
                                if let Ok(was_fs) = eval.recv::<bool>().await {
                                    if !was_fs {
                                        stop_active_streaming_session(&api_e, &fn_e, active_party, normal_cast_info, projector_mode);
                                        on_close.call(());
                                    }
                                } else {
                                    stop_active_streaming_session(&api_e, &fn_e, active_party, normal_cast_info, projector_mode);
                                    on_close.call(());
                                }
                            });
                        }
                    }
                    Key::Character(ref c) if c == " " => {
                        spawn(async move {
                            player_toggle();
                        });
                    }
                    Key::ArrowLeft => {
                        if is_image {
                            if let Some(ref p) = key_prev {
                                on_select.call(p.clone());
                            }
                        } else {
                            spawn(async move {
                                player_seek(-5.0);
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
                                player_seek(5.0);
                            });
                        }
                    }
                    Key::Character(ref c) if c == "j" || c == "J" => {
                        spawn(async move {
                            player_seek(-10.0);
                        });
                    }
                    Key::Character(ref c) if c == "l" || c == "L" => {
                        spawn(async move {
                            player_seek(10.0);
                        });
                    }
                    Key::ArrowUp => {
                        let new_v = (volume() + 10.0).min(200.0);
                        volume.set(new_v);
                        spawn(async move {
                            set_player_volume(new_v as u32);
                        });
                    }
                    Key::ArrowDown => {
                        let new_v = (volume() - 10.0).max(0.0);
                        volume.set(new_v);
                        spawn(async move {
                            set_player_volume(new_v as u32);
                        });
                    }
                    Key::Character(ref c) if c == "m" || c == "M" => {
                        spawn(async move {
                            player_mute_toggle();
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
                            player_screenshot(&fn_copy);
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
                    Key::Character(ref c) if c == "i" || c == "I" => {
                        if is_image {
                            if drawer() == Some("info") { drawer.set(None); } else { drawer.set(Some("info")); }
                        } else {
                            if drawer() == Some("details") { drawer.set(None); } else { drawer.set(Some("details")); }
                        }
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
                        ondoubleclick: move |e| {
                            if !screen_locked() {
                                let action = gesture_prefs().video_double_tap.clone();
                                let cx = e.client_coordinates().x;
                                match action.as_str() {
                                    "off" => {}
                                    "play_pause" => {
                                        spawn(async move {
                                            let _ = document::eval(
                                                "let v = document.querySelector('.player-video');
                                                 if (!v) return;
                                                 if (v.paused) { v.play().catch(function(){}); } else { v.pause(); }
                                                 if (window.__fastmojo_player && window.__fastmojo_player.showGestureHud) {
                                                     window.__fastmojo_player.showGestureHud(v.paused ? 'Paused' : 'Playing');
                                                 }"
                                            );
                                        });
                                    }
                                    "seek" => {
                                        spawn(async move {
                                            let _ = document::eval(&format!(
                                                "let st = document.querySelector('.theatre-video-stage');
                                                 let rel = 0.5;
                                                 if (st) {{
                                                     let r = st.getBoundingClientRect();
                                                     rel = ({cx} - r.left) / Math.max(1, r.width);
                                                 }}
                                                 let v = document.querySelector('.player-video');
                                                 if (!v) return;
                                                 if (rel < 0.33) {{
                                                     v.currentTime = Math.max(0, (v.currentTime || 0) - 10);
                                                     if (window.__fastmojo_player) {{
                                                         if (window.__fastmojo_player.syncScrubberUi) window.__fastmojo_player.syncScrubberUi(v.currentTime, v.duration || 0);
                                                         if (window.__fastmojo_player.showGestureHud) window.__fastmojo_player.showGestureHud('« 10s');
                                                     }}
                                                 }} else if (rel > 0.67) {{
                                                     let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : (v.currentTime || 0) + 10;
                                                     v.currentTime = Math.min(dur, (v.currentTime || 0) + 10);
                                                     if (window.__fastmojo_player) {{
                                                         if (window.__fastmojo_player.syncScrubberUi) window.__fastmojo_player.syncScrubberUi(v.currentTime, v.duration || 0);
                                                         if (window.__fastmojo_player.showGestureHud) window.__fastmojo_player.showGestureHud('10s »');
                                                     }}
                                                 }} else {{
                                                     if (v.paused) {{ v.play().catch(function(){{}}); }} else {{ v.pause(); }}
                                                     if (window.__fastmojo_player && window.__fastmojo_player.showGestureHud) {{
                                                         window.__fastmojo_player.showGestureHud(v.paused ? 'Paused' : 'Playing');
                                                     }}
                                                 }}"
                                            ));
                                        });
                                    }
                                    _ => {
                                        spawn(async move {
                                            let _ = document::eval(&format!(
                                                "let st = document.querySelector('.theatre-video-stage');
                                                 if (st) {{
                                                     let r = st.getBoundingClientRect();
                                                     let rel = ({cx} - r.left) / Math.max(1, r.width);
                                                     if (rel < 0.33 || rel > 0.67) return;
                                                 }}
                                                 let el = document.getElementById('fastmojo-theatre-root');
                                                 let bar = document.getElementById('theatre-status-meta-bar');
                                                 if (el) {{
                                                     if (document.fullscreenElement) {{
                                                         document.exitFullscreen().catch(function(){{}});
                                                         if (bar) bar.style.display = 'flex';
                                                         el.classList.remove('is-fullscreen');
                                                         el.classList.remove('is-expanded');
                                                     }} else {{
                                                         el.requestFullscreen().catch(function(){{}});
                                                         if (bar) bar.style.display = 'none';
                                                         el.classList.add('is-fullscreen');
                                                         el.classList.add('is-expanded');
                                                     }}
                                                 }}"
                                            ));
                                        });
                                    }
                                }
                            }
                        },
                        div {
                            id: "theatre-gesture-hud",
                            class: "theatre-gesture-hud",
                            aria_live: "polite",
                        }

                        {
                            let tracks_snap = audio_tracks.read();
                            let cur_idx = selected_audio_track();
                            let selected_meta = cur_idx.and_then(|idx| tracks_snap.iter().find(|t| t.audio_index == idx));
                            let start_sec_val = alt_start_sec();
                            let stream_nonce_val = alt_stream_nonce();
                            let needs_alt_audio = if html5_audio_tracks_mode() || alt_audio_failed() {
                                false
                            } else {
                                match (cur_idx, selected_meta) {
                                    (Some(idx), Some(meta)) => idx > 0 || !is_web_playable_audio_codec(&meta.codec),
                                    (Some(idx), None) => idx > 0,
                                    (None, _) => false,
                                }
                            };
                            let alt_audio_url: Option<String> = if is_video && needs_alt_audio {
                                let t_idx = cur_idx.unwrap_or(0);
                                if !is_local {
                                    Some(api.media_audio_stream_url_at(&filename, t_idx, start_sec_val))
                                } else if let Some(lid) = extract_local_stream_id(&url) {
                                    Some(api.local_audio_stream_url_at(&lid, t_idx, start_sec_val))
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            let has_alt_flag = alt_audio_url.is_some();
                            let muted_flag = is_muted();
                            let vol_pct = volume();
                            rsx! {
                                video {
                                    key: "{url}",
                                    src: "{url}",
                                    autoplay: true,
                                    muted: has_alt_flag || muted_flag,
                                    loop: loop_mode() || repeat_mode() == "one",
                                    class: "player-video",
                                    style: "object-fit: {video_object_fit}; {video_aspect_style} filter: {filter_style}; transform: {transform_style}; transition: transform 200ms ease, aspect-ratio 200ms ease;",
                                    onerror: move |_| {
                                        media_error.set(Some(
                                            "Unable to play or stream this media file right now. Check connection or try the Native player button.".to_string()
                                        ));
                                    },
                                    onloadedmetadata: move |_| {
                                        let seek_back = resume_time_after_switch();
                                        if seek_back.is_some() {
                                            resume_time_after_switch.set(None);
                                        }
                                        let tracks_empty_now = audio_tracks.read().is_empty();
                                        spawn(async move {
                                            if let Some(t) = seek_back {
                                                let _ = document::eval(&format!(
                                                    "let v = document.querySelector('.player-video'); if (v && {t} > 0) v.currentTime = {t};"
                                                ));
                                            }
                                            if tracks_empty_now {
                                                let mut ev = document::eval(
                                                    "try { \
                                                        const v = document.querySelector('.player-video'); \
                                                        if (v && v.audioTracks && v.audioTracks.length > 0) { \
                                                            const arr = []; \
                                                            for (let i = 0; i < v.audioTracks.length; i++) { \
                                                                const t = v.audioTracks[i]; \
                                                                arr.push(i + '\\t' + (t.language || 'und') + '\\t' + (t.label || '') + '\\t' + (t.enabled ? '1' : '0')); \
                                                            } \
                                                            dioxus.send(arr.join('\\n')); \
                                                        } else { dioxus.send(''); } \
                                                    } catch (_) { dioxus.send(''); }"
                                                );
                                                if let Ok(raw) = ev.recv::<String>().await {
                                                    if !raw.trim().is_empty() && audio_tracks.read().is_empty() {
                                                        let mut parsed = Vec::new();
                                                        let mut active_idx = None;
                                                        for line in raw.lines() {
                                                            let cols: Vec<&str> = line.split('\t').collect();
                                                            if cols.len() >= 4 {
                                                                let idx = cols[0].parse::<usize>().unwrap_or(parsed.len());
                                                                let lang = cols[1].to_string();
                                                                let title = cols[2].to_string();
                                                                let enabled = cols[3] == "1";
                                                                if enabled && active_idx.is_none() {
                                                                    active_idx = Some(idx);
                                                                }
                                                                parsed.push(MediaAudioTrack {
                                                                    stream_index: idx,
                                                                    audio_index: idx,
                                                                    codec: "BROWSER".to_string(),
                                                                    language: lang,
                                                                    title,
                                                                    channels: 0,
                                                                    bit_rate: None,
                                                                });
                                                            }
                                                        }
                                                        if !parsed.is_empty() {
                                                            html5_audio_tracks_mode.set(true);
                                                            selected_audio_track.set(Some(active_idx.unwrap_or(0)));
                                                            audio_tracks.set(parsed);
                                                        }
                                                    }
                                                }
                                            }
                                            let _ = document::eval("if (window.__fastmojo_player && window.__fastmojo_player.bindVideo) window.__fastmojo_player.bindVideo();");
                                            let _ = document::eval(&format!(
                                                "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) window.__fastmojo_player.syncAltAudio({has_alt_flag}, {muted_flag}, {vol_pct}, {start_sec_val:.3});"
                                            ));
                                        });
                                    },
                                    oncanplay: move |_| {
                                        spawn(async move {
                                            let _ = document::eval("if (window.__fastmojo_player && window.__fastmojo_player.bindScrubber) window.__fastmojo_player.bindScrubber();");
                                            let _ = document::eval(&format!(
                                                "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) window.__fastmojo_player.syncAltAudio({has_alt_flag}, {muted_flag}, {vol_pct}, {start_sec_val:.3});"
                                            ));
                                        });
                                    },
                                    onseeked: move |_| {
                                        if has_alt_flag {
                                            let base_sec = start_sec_val;
                                            spawn(async move {
                                                let mut ev = document::eval(&format!(
                                                    "try {{ \
                                                        const v = document.querySelector('.player-video'); \
                                                        const a = document.getElementById('theatre-alt-audio'); \
                                                        if (!v || !isFinite(v.currentTime)) {{ dioxus.send(''); return; }} \
                                                        const vc = v.currentTime; \
                                                        const ac = (a && isFinite(a.currentTime)) ? a.currentTime : 0; \
                                                        if (vc < ({base_sec} - 0.5) || Math.abs(vc - ({base_sec} + ac)) > 2.5) {{ \
                                                            dioxus.send(String(vc)); \
                                                        }} else {{ \
                                                            dioxus.send(''); \
                                                        }} \
                                                    }} catch (_) {{ dioxus.send(''); }}"
                                                ));
                                                if let Ok(raw) = ev.recv::<String>().await {
                                                    if let Ok(new_t) = raw.trim().parse::<f64>() {
                                                        alt_start_sec.set(new_t.max(0.0));
                                                        alt_stream_nonce.set(alt_stream_nonce() + 1);
                                                    }
                                                }
                                            });
                                        }
                                    },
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
                                if let Some(ref aurl) = alt_audio_url {
                                    audio {
                                        id: "theatre-alt-audio",
                                        key: "{aurl}:{stream_nonce_val}",
                                        src: "{aurl}",
                                        autoplay: true,
                                        preload: "auto",
                                        muted: muted_flag,
                                        loop: loop_mode() || repeat_mode() == "one",
                                        style: "display: none;",
                                        oncanplay: move |_| {
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) window.__fastmojo_player.syncAltAudio(true, {muted_flag}, {vol_pct}, {start_sec_val:.3});"
                                                ));
                                            });
                                        },
                                        onerror: move |_| {
                                            let wanted_track = cur_idx.unwrap_or(0);
                                            spawn(async move {
                                                let mut ev = document::eval(&format!(
                                                    "try {{ \
                                                        const v = document.querySelector('.player-video'); \
                                                        const rawSrc = v ? (v.currentSrc || v.src || '') : ''; \
                                                        const pos = v ? (v.currentTime || 0) : 0; \
                                                        if (window.FastMojoNative && rawSrc) {{ \
                                                            if (v) v.pause(); \
                                                            window.FastMojoNative.postMessage(JSON.stringify({{ \
                                                                type: 'native_player_open', \
                                                                url: rawSrc, \
                                                                positionSec: pos, \
                                                                audioTrack: {wanted_track} \
                                                            }})); \
                                                            dioxus.send('ANDROID'); \
                                                        }} else {{ \
                                                            dioxus.send('WEB'); \
                                                        }} \
                                                    }} catch (_) {{ dioxus.send('WEB'); }}"
                                                ));
                                                if let Ok("ANDROID") = ev.recv::<String>().await.as_deref() {
                                                    toast.info("Switched to Native ExoPlayer for multi-audio track");
                                                } else {
                                                    alt_audio_failed.set(true);
                                                    toast.info("Switched-track stream unavailable; restored video audio");
                                                }
                                            });
                                        },
                                    }
                                }
                            }
                        }

                        if projector_mode() {
                            div {
                                class: "projector-silent-overlay",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "projector-silent-card",
                                    span { class: "stream-mode-chip", "Projector Mode • Silent Background" }
                                    h3 { "Host Streaming Silently" }
                                    p {
                                        "Local audio/video dimmed and Windows idle sleep is inhibited. TV & Movie Party viewers keep watching uninterrupted."
                                    }
                                    div { class: "projector-silent-actions",
                                        if active_party.read().is_some() {
                                            span { class: "theatre-pill-badge", "{party_viewers()} watching" }
                                        }
                                        button {
                                            class: "button danger sm",
                                            onclick: {
                                                let api = api.clone();
                                                let fn_stop = filename.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let fn_s = fn_stop.clone();
                                                    let party_opt = active_party.read().clone();
                                                    let norm_opt = normal_cast_info.read().clone();
                                                    projector_mode.set(false);
                                                    active_party.set(None);
                                                    normal_cast_info.set(None);
                                                    spawn(async move {
                                                        let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                        if let Some(p) = party_opt {
                                                            let _ = api.control_party(&p.party_id, &p.host_secret, "stop", None, None, None, None, Some(false), None).await;
                                                        }
                                                        if norm_opt.is_some() {
                                                            let _ = api.disable_normal_stream(&fn_s).await;
                                                        }
                                                        let _ = api.set_projector_mode(false).await;
                                                    });
                                                    toast.info("Streaming & Projector Mode stopped; Windows sleep restored.");
                                                }
                                            },
                                            "Stop Streaming"
                                        }
                                        button {
                                            class: "button secondary sm",
                                            onclick: {
                                                let api = api.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let party_opt = active_party.read().clone();
                                                    projector_mode.set(false);
                                                    spawn(async move {
                                                        let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                        if let Some(p) = party_opt {
                                                            let _ = api.control_party(&p.party_id, &p.host_secret, "projector", None, None, None, None, Some(false), None).await;
                                                        } else {
                                                            let _ = api.set_projector_mode(false).await;
                                                        }
                                                    });
                                                }
                                            },
                                            "Show Local Video"
                                        }
                                    }
                                }
                            }
                        }

                        // Audio-Only / Background Mode dim overlay (video stream keeps playing)
                        if audio_only_mode() {
                            button {
                                class: "mx-audio-only-overlay",
                                r#type: "button",
                                aria_label: "Restore video display",
                                onclick: move |e| {
                                    e.stop_propagation();
                                    audio_only_mode.set(false);
                                },
                                Icon { kind: IconKind::Headphones, size: 42 }
                                span { class: "mx-audio-only-title", "Audio Only" }
                                span { class: "mx-audio-only-hint", "Tap to restore video" }
                            }
                        }

                                                // Screen Lock Shield (100% transparent, 0 quality loss, unlock at bottom)
                        if screen_locked() {
                            div { class: "screen-lock-shield",
                                onclick: move |e| e.stop_propagation(),
                                button {
                                    class: "unlock-screen-button",
                                    title: "Click to Unlock Controls (or press K)",
                                    aria_label: "Unlock player controls",
                                    onclick: move |_| screen_locked.set(false),
                                    Icon { kind: IconKind::Unlock, size: 16 }
                                    span { "Tap to Unlock" }
                                }
                            }
                        }
                    }

                    // Top Floating HUD Bar (MX-style: Back, Title, Audio, Subtitle, Decoder, Overflow)
                    if !screen_locked() {
                        div { class: "hud-top-bar mx-hud-top",
                            onclick: move |e| e.stop_propagation(),
                            div { class: "mx-top-left",
                                button {
                                    id: "theatre-back-btn",
                                    class: "mx-icon-btn",
                                    r#type: "button",
                                    title: "Back / Exit (Esc)",
                                    aria_label: "Exit player",
                                    onclick: move |_| {
                                        if is_expanded() {
                                            is_expanded.set(false);
                                            spawn(async move {
                                                let _ = document::eval(
                                                    "if (document.fullscreenElement) document.exitFullscreen().catch(function(){});
                                                     let el = document.getElementById('fastmojo-theatre-root');
                                                     if (el) { el.classList.remove('is-fullscreen'); el.classList.remove('is-expanded'); }"
                                                );
                                            });
                                        } else {
                                            stop_active_streaming_session(&api_back, &fn_back, active_party, normal_cast_info, projector_mode);
                                            on_close.call(());
                                        }
                                    },
                                    Icon { kind: IconKind::ChevronLeft, size: 22 }
                                }
                                div { class: "hud-movie-title mx-movie-title", title: "{filename}", "{filename}" }
                            }

                            div { class: "mx-top-right",
                                button {
                                    class: if drawer() == Some("audio_eq") { "mx-icon-btn active" } else { "mx-icon-btn" },
                                    r#type: "button",
                                    title: "Audio Track, Volume Boost & Equalizer",
                                    aria_label: "Audio track and equalizer",
                                    onclick: move |_| {
                                        if drawer() == Some("audio_eq") { drawer.set(None); } else { drawer.set(Some("audio_eq")); }
                                    },
                                    Icon { kind: IconKind::Music, size: 19 }
                                }
                                button {
                                    class: if drawer() == Some("subtitles") || sub_filename.read().is_some() { "mx-icon-btn active" } else { "mx-icon-btn" },
                                    r#type: "button",
                                    title: "Subtitles & Sync",
                                    aria_label: "Subtitles",
                                    onclick: move |_| {
                                        if drawer() == Some("subtitles") { drawer.set(None); } else { drawer.set(Some("subtitles")); }
                                    },
                                    Icon { kind: IconKind::Subtitles, size: 19 }
                                }
                                button {
                                    class: if drawer() == Some("decoder") { "mx-decoder-chip active" } else { "mx-decoder-chip" },
                                    r#type: "button",
                                    title: "Select Decoder Mode (HW / HW+ / SW)",
                                    aria_label: "Select decoder mode, currently {hw_mode()}",
                                    onclick: move |_| {
                                        if drawer() == Some("decoder") { drawer.set(None); } else { drawer.set(Some("decoder")); }
                                    },
                                    "{hw_mode()}"
                                }
                                button {
                                    class: "mx-decoder-chip",
                                    r#type: "button",
                                    title: "Open in Native Player (ExoPlayer / libmpv)",
                                    aria_label: "Open in native hardware player",
                                    onclick: move |_| {
                                        spawn(async move {
                                            let mut ev = document::eval(
                                                "try { \
                                                    const v = document.querySelector('.player-video'); \
                                                    const rawSrc = v ? (v.currentSrc || v.src || '') : ''; \
                                                    const pos = v ? (v.currentTime || 0) : 0; \
                                                    if (!rawSrc) { dioxus.send('NO_SRC'); return; } \
                                                    const msg = JSON.stringify({ type: 'native_player_open', url: rawSrc, positionSec: pos }); \
                                                    if (window.FastMojoNative) { if (v) v.pause(); window.FastMojoNative.postMessage(msg); dioxus.send('OK'); return; } \
                                                    if (window.ipc && window.ipc.postMessage) { if (v) v.pause(); window.ipc.postMessage(msg); dioxus.send('OK'); return; } \
                                                    dioxus.send('WEB'); \
                                                } catch (_) { dioxus.send('ERR'); }",
                                            );
                                            match ev.recv::<String>().await.as_deref() {
                                                Ok("OK") => toast.success("Launched Native Player"),
                                                Ok("WEB") => toast.info("Native player requires the Android or Windows Desktop app"),
                                                _ => toast.error("Could not launch native player"),
                                            }
                                        });
                                    },
                                    "Native"
                                }
                                button {
                                    class: if drawer() == Some("overflow") { "mx-icon-btn active" } else { "mx-icon-btn" },
                                    r#type: "button",
                                    title: "More Options (Cast, Movie Party, Seekbar Style, Trim, Info)",
                                    aria_label: "More player options",
                                    onclick: move |_| {
                                        if drawer() == Some("overflow") { drawer.set(None); } else { drawer.set(Some("overflow")); }
                                    },
                                    Icon { kind: IconKind::MoreVertical, size: 20 }
                                }
                            }
                        }

                        // Collapsible Left Quick-Icon Strip (Image 5)
                        div { class: "mx-quick-strip",
                            onclick: move |e| e.stop_propagation(),
                            button {
                                class: if drawer() == Some("audio_eq") { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: "Equalizer & Volume Boost",
                                aria_label: "Equalizer and volume boost",
                                onclick: move |_| {
                                    if drawer() == Some("audio_eq") { drawer.set(None); } else { drawer.set(Some("audio_eq")); }
                                },
                                Icon { kind: IconKind::Sliders, size: 19 }
                            }
                            button {
                                class: if (playback_rate() - 1.0).abs() > 0.01 { "mx-quick-btn mx-speed-btn active" } else { "mx-quick-btn mx-speed-btn" },
                                r#type: "button",
                                title: "Cycle Playback Speed",
                                aria_label: "Playback speed {playback_rate()}x, tap to cycle",
                                onclick: move |_| {
                                    let next_r = match playback_rate() {
                                        r if (r - 1.0).abs() < 0.05 => 1.25,
                                        r if (r - 1.25).abs() < 0.05 => 1.5,
                                        r if (r - 1.5).abs() < 0.05 => 2.0,
                                        r if (r - 2.0).abs() < 0.05 => 0.5,
                                        r if (r - 0.5).abs() < 0.05 => 0.75,
                                        _ => 1.0,
                                    };
                                    playback_rate.set(next_r);
                                    spawn(async move {
                                        let _ = document::eval(&format!(
                                            "let v = document.querySelector('.player-video'); if (v) v.playbackRate = {next_r};"
                                        ));
                                    });
                                },
                                if (playback_rate() - playback_rate().round()).abs() < 0.01 {
                                    "{playback_rate():.0}X"
                                } else {
                                    "{playback_rate()}X"
                                }
                            }
                            button {
                                class: if vid_fav() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: if vid_fav() { "Remove from Favourites" } else { "Add to Favourites" },
                                aria_label: if vid_fav() { "Remove from Favourites" } else { "Add to Favourites" },
                                aria_pressed: vid_fav(),
                                onclick: {
                                    let fk = fav_key_init.clone();
                                    let api_fav = api.clone();
                                    move |_| {
                                        let next = !vid_fav();
                                        vid_fav.set(next);
                                        let fk_j = serde_json::to_string(&fk).unwrap_or_else(|_| "\"\"".to_string());
                                        let _ = document::eval(&format!(
                                            "try {{ \
                                                let l = JSON.parse(localStorage.getItem('fma_gallery_favs') || '[]'); \
                                                if (!Array.isArray(l)) l = []; \
                                                const i = l.indexOf({fk_j}); \
                                                if ({next}) {{ if (i < 0) l.push({fk_j}); }} \
                                                else {{ if (i >= 0) l.splice(i, 1); }} \
                                                localStorage.setItem('fma_gallery_favs', JSON.stringify(l)); \
                                            }} catch (_) {{}}"
                                        ));
                                        sync_favorites_to_device(&api_fav, &[fk.clone()], next);
                                    }
                                },
                                svg {
                                    width: "19",
                                    height: "19",
                                    view_box: "0 0 24 24",
                                    fill: if vid_fav() { "#ef4444" } else { "none" },
                                    stroke: if vid_fav() { "#ef4444" } else { "currentColor" },
                                    stroke_width: "1.9",
                                    stroke_linecap: "round",
                                    stroke_linejoin: "round",
                                    path { d: "M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z" }
                                }
                            }
                            button {
                                class: "mx-quick-btn",
                                r#type: "button",
                                title: "Capture Frame Snapshot (S)",
                                aria_label: "Capture frame snapshot",
                                onclick: {
                                    let fn_copy = filename.clone();
                                    move |_| {
                                        let fn_str = fn_copy.clone();
                                        spawn(async move {
                                            let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.takeScreenshot('{fn_str}');"));
                                        });
                                    }
                                },
                                Icon { kind: IconKind::Camera, size: 19 }
                            }
                            button {
                                class: if audio_only_mode() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: "Audio-Only Background Mode",
                                aria_label: "Toggle audio-only mode",
                                aria_pressed: audio_only_mode(),
                                onclick: move |_| audio_only_mode.set(!audio_only_mode()),
                                Icon { kind: IconKind::Headphones, size: 19 }
                            }
                            button {
                                class: if rotation() != 0 { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: "Rotate Video 90° (R)",
                                aria_label: "Rotate video 90 degrees",
                                onclick: move |_| rotation.set((rotation() + 90) % 360),
                                Icon { kind: IconKind::Rotate, size: 19 }
                            }
                            if quick_strip_open() {
                                button {
                                    class: "mx-quick-btn",
                                    r#type: "button",
                                    title: "Rewind 10 seconds (J / ←)",
                                    aria_label: "Rewind 10 seconds",
                                    onclick: move |_| {
                                        spawn(async move {
                                            player_seek(-10.0);
                                        });
                                    },
                                    Icon { kind: IconKind::Rewind10, size: 19 }
                                }
                                button {
                                    class: "mx-quick-btn",
                                    r#type: "button",
                                    title: "Forward 10 seconds (L / →)",
                                    aria_label: "Forward 10 seconds",
                                    onclick: move |_| {
                                        spawn(async move {
                                            player_seek(10.0);
                                        });
                                    },
                                    Icon { kind: IconKind::Forward10, size: 19 }
                                }
                                button {
                                    class: if night_mode() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                    r#type: "button",
                                    title: "Night Mode",
                                    aria_label: "Toggle night mode",
                                    aria_pressed: night_mode(),
                                    onclick: move |_| night_mode.set(!night_mode()),
                                    Icon { kind: IconKind::Moon, size: 18 }
                                }
                                button {
                                    class: if mirror_mode() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                    r#type: "button",
                                    title: "Mirror Video Horizontally",
                                    aria_label: "Toggle mirror mode",
                                    aria_pressed: mirror_mode(),
                                    onclick: move |_| mirror_mode.set(!mirror_mode()),
                                    Icon { kind: IconKind::FlipHorizontal, size: 18 }
                                }
                                button {
                                    class: if drawer() == Some("seek_theme") { "mx-quick-btn active" } else { "mx-quick-btn" },
                                    r#type: "button",
                                    title: "Seekbar Style (Circle, Bar, F1, Bus, Custom Photo/Sticker)",
                                    aria_label: "Seekbar style",
                                    onclick: move |_| {
                                        if drawer() == Some("seek_theme") { drawer.set(None); } else { drawer.set(Some("seek_theme")); }
                                    },
                                    Icon { kind: IconKind::Settings, size: 18 }
                                }
                            }
                            button {
                                class: "mx-quick-btn",
                                r#type: "button",
                                title: if quick_strip_open() { "Collapse quick tools" } else { "More quick tools" },
                                aria_label: if quick_strip_open() { "Collapse quick tools" } else { "More quick tools" },
                                aria_expanded: quick_strip_open(),
                                onclick: move |_| quick_strip_open.set(!quick_strip_open()),
                                if quick_strip_open() {
                                    Icon { kind: IconKind::ChevronLeft, size: 18 }
                                } else {
                                    Icon { kind: IconKind::ChevronRight, size: 18 }
                                }
                            }
                        }

                                                // Bottom Floating HUD Hub (3-Tier Categorized Structure)
                        div { class: "hud-bottom-hub",
                            onclick: move |e| e.stop_propagation(),

                            // Tier 1: Scrubber Lane (Full Width, flanked by Current Time & Remaining Time)
                            div { class: "theatre-scrubber-lane",
                                span { id: "theatre-cur-time", class: "theatre-time-badge time-current", "00:00" }
                                {
                                    let st = seek_theme();
                                    let track_cls = match st.as_str() {
                                        "f1" => "theatre-track-wrapper theme-f1",
                                        "bus" => "theatre-track-wrapper theme-bus",
                                        "bar" => "theatre-track-wrapper theme-bar",
                                        _ => "theatre-track-wrapper",
                                    };
                                    let thumb_cls = match st.as_str() {
                                        "bar" => "theatre-scrubber-thumb thumb-bar",
                                        "f1" | "bus" | "custom" => "theatre-scrubber-thumb thumb-emoji",
                                        _ => "theatre-scrubber-thumb",
                                    };
                                    rsx! {
                                        div {
                                            id: "theatre-track-wrapper",
                                            class: "{track_cls}",
                                            role: "slider",
                                            tabindex: "0",
                                            aria_label: "Seek timeline",
                                            title: "Click or drag to seek",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                let client_x = e.client_coordinates().x;
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "if (window.__fastmojo_player && window.__fastmojo_player.seekAtClientX) window.__fastmojo_player.seekAtClientX({client_x});"
                                                    ));
                                                });
                                            },
                                            div { id: "theatre-progress-fill", class: "theatre-progress-fill" }
                                            div { id: "theatre-scrubber-thumb", class: "{thumb_cls}",
                                                if st == "f1" {
                                                    span { class: "seek-emoji-badge", "🏎️" }
                                                } else if st == "bus" {
                                                    span { class: "seek-emoji-badge", "🚌" }
                                                } else if st == "custom" {
                                                    if seek_custom_is_img() {
                                                        img { src: "{seek_custom_src()}", class: "seek-custom-img", alt: "Seek" }
                                                    } else {
                                                        span { class: "seek-emoji-badge", "{seek_custom_src()}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                span { id: "theatre-rem-time", class: "theatre-time-badge time-remaining", "-00:00" }
                            }

                            // Single Bottom Transport Row (Image 5: Lock | Prev / Play / Next | Aspect + Fullscreen)
                            div { class: "mx-transport-row",
                                div { class: "mx-transport-left",
                                    button {
                                        class: "mx-icon-btn",
                                        r#type: "button",
                                        title: "Screen Lock (Kid Lock) - K",
                                        aria_label: "Lock player controls",
                                        onclick: move |_| screen_locked.set(true),
                                        Icon { kind: IconKind::Lock, size: 20 }
                                    }
                                    button {
                                        class: "mx-icon-btn mx-desktop-mute-btn",
                                        r#type: "button",
                                        title: "Mute / Unmute (M)",
                                        aria_label: if is_muted() { "Unmute audio" } else { "Mute audio" },
                                        aria_pressed: is_muted(),
                                        onclick: move |_| {
                                            let next_m = !is_muted();
                                            is_muted.set(next_m);
                                            let vol_pct = volume();
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "let a = document.getElementById('theatre-alt-audio'); \
                                                     if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) {{ \
                                                         window.__fastmojo_player.syncAltAudio(!!(a && a.getAttribute('src')), {next_m}, {vol_pct}); \
                                                     }} else {{ \
                                                         let v = document.querySelector('.player-video'); if (v) v.muted = {next_m}; \
                                                     }}"
                                                ));
                                            });
                                        },
                                        if is_muted() {
                                            Icon { kind: IconKind::VolumeMute, size: 20 }
                                        } else {
                                            Icon { kind: IconKind::Volume, size: 20 }
                                        }
                                    }
                                }

                                div { class: "mx-transport-center",
                                    if let Some(prev) = prev_name.clone() {
                                        button {
                                            id: "theatre-prev-btn",
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Previous in Playlist",
                                            aria_label: "Previous in playlist",
                                            onclick: move |_| on_select.call(prev.clone()),
                                            Icon { kind: IconKind::SkipBack, size: 24 }
                                        }
                                    } else {
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Rewind 10 seconds (J / ←)",
                                            aria_label: "Rewind 10 seconds",
                                            onclick: move |_| {
                                                spawn(async move {
                                                    let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime -= 10;");
                                                });
                                            },
                                            Icon { kind: IconKind::Rewind10, size: 24 }
                                        }
                                    }
                                    button {
                                        id: "theatre-play-btn",
                                        class: "play-pause-btn mx-play-btn is-playing",
                                        r#type: "button",
                                        title: "Play / Pause (Space)",
                                        aria_label: "Play or pause",
                                        onclick: move |_| {
                                            spawn(async move {
                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { if (v.paused) v.play(); else v.pause(); }");
                                            });
                                        },
                                        span { class: "play-icon", Icon { kind: IconKind::Play, size: 30 } }
                                        span { class: "pause-icon", Icon { kind: IconKind::Pause, size: 30 } }
                                    }
                                    if let Some(next) = next_name.clone() {
                                        button {
                                            id: "theatre-next-btn",
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Next in Playlist",
                                            aria_label: "Next in playlist",
                                            onclick: move |_| on_select.call(next.clone()),
                                            Icon { kind: IconKind::SkipForward, size: 24 }
                                        }
                                    } else {
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Forward 10 seconds (L / →)",
                                            aria_label: "Forward 10 seconds",
                                            onclick: move |_| {
                                                spawn(async move {
                                                    player_seek(10.0);
                                                });
                                            },
                                            Icon { kind: IconKind::Forward10, size: 24 }
                                        }
                                    }
                                }

                                div { class: "mx-transport-right",
                                    {
                                        let ar_cur = aspect_ratio();
                                        let ar_short: &str = match ar_cur.as_str() {
                                            "contain" => "Fit",
                                            "cover" => "Fill",
                                            "1.43" => "1.43",
                                            "1.90" => "1.90",
                                            "16:9" => "16:9",
                                            "4:3" => "4:3",
                                            "21:9" => "21:9",
                                            _ => "Fit",
                                        };
                                        rsx! {
                                            button {
                                                class: if drawer() == Some("aspect") { "mx-decoder-chip mx-aspect-btn active" } else { "mx-decoder-chip mx-aspect-btn" },
                                                r#type: "button",
                                                style: "display: inline-flex; align-items: center; gap: 5px; width: auto; padding: 0 9px;",
                                                title: "Aspect Ratio & Live Preview (Fit, Fill, 1.43:1 IMAX, 1.90:1 IMAX, 16:9, 4:3, 21:9)",
                                                aria_label: "Aspect ratio preview and selector, currently {aspect_ratio()}",
                                                onclick: move |_| {
                                                    if drawer() == Some("aspect") {
                                                        drawer.set(None);
                                                    } else {
                                                        drawer.set(Some("aspect"));
                                                    }
                                                },
                                                Icon { kind: IconKind::AspectRatio, size: 17 }
                                                span { "{ar_short}" }
                                            }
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
                                        aria_label: "Audio volume level",
                                        min: "0",
                                        max: "200",
                                        step: "5",
                                        value: "{volume()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<f64>() {
                                                volume.set(val);
                                                spawn(async move {
                                                    set_player_volume(val as u32);
                                                });
                                            }
                                        },
                                    }
                                    span {
                                        class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                        if volume() > 100.0 {
                                            "{volume():.0}% Boost"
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
                                                aria_label: "Quick image adjustments",
                                                onclick: move |_| photo_edit_open.set(!photo_edit_open()),
                                                Icon { kind: IconKind::Edit, size: 15 }
                                                span { "Edit" }
                                            }
                                            button {
                                                class: "photo-tool-btn",
                                                title: "Rotate 90° (R)",
                                                aria_label: "Rotate 90 degrees",
                                                onclick: move |_| rotation.set((rotation() + 90) % 360),
                                                Icon { kind: IconKind::Rotate, size: 16 }
                                            }
                                            button {
                                                class: if mirror_mode() { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Flip Horizontal",
                                                aria_label: "Flip horizontal",
                                                onclick: move |_| mirror_mode.set(!mirror_mode()),
                                                Icon { kind: IconKind::FlipHorizontal, size: 16 }
                                            }
                                            a {
                                                class: "photo-tool-btn",
                                                href: "{url}",
                                                download: "{filename}",
                                                title: "Save / Download Image",
                                                aria_label: "Download image",
                                                Icon { kind: IconKind::Download, size: 16 }
                                            }
                                            button {
                                                class: "photo-tool-btn",
                                                title: "Print Image",
                                                aria_label: "Print image",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        print_page();
                                                    });
                                                },
                                                Icon { kind: IconKind::File, size: 16 }
                                            }
                                            button {
                                                class: if drawer() == Some("share") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Share Image",
                                                aria_label: "Share image",
                                                onclick: move |_| {
                                                    if drawer() == Some("share") { drawer.set(None); } else { drawer.set(Some("share")); }
                                                },
                                                Icon { kind: IconKind::Share, size: 16 }
                                            }
                                            button {
                                                class: "photo-tool-btn danger-btn",
                                                title: "Delete Image",
                                                aria_label: "Delete image",
                                                onclick: move |_| confirm_delete.set(true),
                                                Icon { kind: IconKind::Trash, size: 16 }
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
                                                    aria_label: "Previous image",
                                                    onclick: move |_| on_select.call(p.clone()),
                                                    Icon { kind: IconKind::SkipBack, size: 16 }
                                                }
                                            }
                                            if let Some(n) = next_img {
                                                button {
                                                    class: "photo-tool-btn",
                                                    title: "Next Image (Right Arrow)",
                                                    aria_label: "Next image",
                                                    onclick: move |_| on_select.call(n.clone()),
                                                    Icon { kind: IconKind::SkipForward, size: 16 }
                                                }
                                            }
                                            button {
                                                class: "photo-openwith-pill",
                                                title: "Open raw image in browser tab",
                                                aria_label: "Open raw image",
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
                                                aria_label: "Close viewer",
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
                                                aria_label: "Previous image",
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
                                                aria_label: "Next image",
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
                                                aria_label: "Toggle queue",
                                                onclick: move |_| {
                                                    if drawer() == Some("queue") { drawer.set(None); } else { drawer.set(Some("queue")); }
                                                },
                                                Icon { kind: IconKind::Playlist, size: 16 }
                                            }
                                            button {
                                                class: if photo_slideshow() { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Advance / Slideshow Next",
                                                aria_label: if photo_slideshow() { "Pause slideshow" } else { "Start slideshow" },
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
                                                aria_label: "File details",
                                                onclick: move |_| {
                                                    if drawer() == Some("info") { drawer.set(None); } else { drawer.set(Some("info")); }
                                                },
                                                Icon { kind: IconKind::InfoCircle, size: 16 }
                                            }
                                            button {
                                                class: if (zoom() - 1.0).abs() < 0.01 { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Reset Fit / 100%",
                                                aria_label: "Reset zoom",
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
                                                aria_label: "Zoom level",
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
                                                aria_label: "Zoom out",
                                                onclick: move |_| zoom.set((zoom() - 0.15).max(0.25)),
                                                Icon { kind: IconKind::ZoomOut, size: 16 }
                                            }

                                            input {
                                                class: "photo-zoom-slider",
                                                r#type: "range",
                                                aria_label: "Zoom slider",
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
                                                aria_label: "Zoom in",
                                                onclick: move |_| zoom.set((zoom() + 0.15).min(4.0)),
                                                Icon { kind: IconKind::ZoomIn, size: 16 }
                                            }

                                            span { class: "photo-bar-divider" }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Toggle Fullscreen (F)",
                                                aria_label: if is_expanded() { "Exit fullscreen" } else { "Enter fullscreen" },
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

            // Graphical Aspect Ratio Comparison Modal
            if drawer() == Some("aspect") {
                div {
                    class: "player-drawer-backdrop aspect-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal aspect-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::AspectRatio, size: 18 }
                                span { "Aspect Ratio Preview" }
                            }
                            button {
                                class: "icon-button sm",
                                aria_label: "Close aspect ratio preview",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            p { class: "muted", "Compare your current video frame across all 7 aspect ratios and click any card to apply:" }
                            div { class: "aspect-compare-grid",
                                for (mode_id, title, coverage, box_style, img_fit) in [
                                    ("contain", "Fit (Original)", "100% Frame • 0 Crop", "width: 86%; height: 86%;", "contain"),
                                    ("cover", "Fill (Crop)", "100% Screen • Crop", "width: 100%; height: 100%;", "cover"),
                                    ("1.43", "1.43:1 IMAX", "~80% W × 100% H", "width: 80%; height: 100%;", "cover"),
                                    ("1.90", "1.90:1 IMAX", "100% W × ~92% H", "width: 100%; height: 92%;", "cover"),
                                    ("16:9", "16:9 Wide", "100% W × 100% H", "width: 100%; height: 100%;", "fill"),
                                    ("4:3", "4:3 Classic", "75% W × 100% H", "width: 75%; height: 100%;", "fill"),
                                    ("21:9", "21:9 Ultra", "100% W × ~76% H", "width: 100%; height: 76%;", "cover"),
                                ] {
                                    {
                                        let is_cur = aspect_ratio() == mode_id;
                                        let m_str = mode_id.to_string();
                                        let frame_src = aspect_frame_url.read().clone();
                                        let inner_img_style = format!("width: 100%; height: 100%; object-fit: {img_fit};");
                                        rsx! {
                                            button {
                                                key: "ar-{mode_id}",
                                                class: if is_cur { "aspect-compare-card active" } else { "aspect-compare-card" },
                                                onclick: move |_| aspect_ratio.set(m_str.clone()),
                                                div { class: "aspect-preview-screen",
                                                    if !frame_src.is_empty() {
                                                        div {
                                                            style: "{box_style} overflow: hidden; display: flex; align-items: center; justify-content: center; border-radius: 3px; border: 1px solid rgba(147, 197, 253, 0.55);",
                                                            img {
                                                                src: "{frame_src}",
                                                                class: "aspect-preview-img",
                                                                style: "{inner_img_style}",
                                                                alt: "{title}",
                                                            }
                                                        }
                                                    } else {
                                                        div { class: "aspect-preview-video", style: "{box_style}",
                                                            span { "{mode_id}" }
                                                        }
                                                    }
                                                }
                                                strong { "{title}" }
                                                span { class: "muted", "{coverage}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Custom Seekbar Thumb & Road Theme Modal
            if drawer() == Some("seek_theme") {
                div {
                    class: "player-drawer-backdrop",
                    style: "align-items: flex-start; padding-top: 72px;",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "🏎️ Seekbar Thumb & Road Theme" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body stack-gap-sm",
                            label { class: "label", "Choose Seekbar Style" }
                            div { class: "format-grid",
                                for (tid, tlabel) in [
                                    ("circle", "● Circle"),
                                    ("bar", "▮ Vertical Bar"),
                                    ("f1", "🏎️ F1 Car + Road"),
                                    ("bus", "🚌 Bus + Road"),
                                    ("custom", "✨ Custom Sticker / Photo"),
                                ] {
                                    {
                                        let is_sel = seek_theme() == tid;
                                        let tid_s = tid.to_string();
                                        rsx! {
                                            button {
                                                key: "seek-{tid}",
                                                class: if is_sel { "format-chip selected" } else { "format-chip" },
                                                onclick: move |_| seek_theme.set(tid_s.clone()),
                                                "{tlabel}"
                                            }
                                        }
                                    }
                                }
                            }
                            if seek_theme() == "custom" {
                                div { class: "stack-gap-sm",
                                    label { class: "label", "Pick a Sticker or Upload Custom Photo" }
                                    div { class: "format-grid",
                                        for emoji in ["🚀", "⚡", "🎬", "🔥", "⭐", "🛸"] {
                                            {
                                                let em = emoji.to_string();
                                                rsx! {
                                                    button {
                                                        key: "em-{emoji}",
                                                        class: if !seek_custom_is_img() && seek_custom_src() == emoji { "format-chip selected" } else { "format-chip" },
                                                        onclick: move |_| {
                                                            seek_custom_is_img.set(false);
                                                            seek_custom_src.set(em.clone());
                                                        },
                                                        "{emoji}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    label {
                                        class: "button secondary sm",
                                        style: "cursor: pointer; width: fit-content;",
                                        r#for: "seek-custom-photo-input",
                                        "Upload Custom Photo / Sticker (.png, .jpg, .webp)"
                                    }
                                    input {
                                        id: "seek-custom-photo-input",
                                        r#type: "file",
                                        accept: "image/*",
                                        style: "display: none;",
                                        onchange: move |_| {
                                            spawn(async move {
                                                let mut ev = document::eval(
                                                    "const el = document.getElementById('seek-custom-photo-input');
                                                     if (el && el.files && el.files[0]) {
                                                         const r = new FileReader();
                                                         r.onload = function() { dioxus.send(r.result); };
                                                         r.readAsDataURL(el.files[0]);
                                                     }"
                                                );
                                                if let Ok(data_url) = ev.recv::<String>().await {
                                                    if !data_url.is_empty() {
                                                        seek_custom_is_img.set(true);
                                                        seek_custom_src.set(data_url);
                                                    }
                                                }
                                            });
                                        },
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
                    class: "mx-side-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "mx-side-sheet",
                        role: "dialog",
                        aria_modal: "true",
                        aria_label: "Subtitle settings",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "mx-side-header",
                            h4 { "Subtitle" }
                            button {
                                class: "mx-icon-btn",
                                r#type: "button",
                                aria_label: "Close subtitle panel",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 18 }
                            }
                        }

                        div { class: "mx-side-body",
                            label { class: "mx-sheet-row", r#for: "load-subtitles-input",
                                Icon { kind: IconKind::Folder, size: 20 }
                                span { "Open" }
                            }
                                input {
                                    class: "sr-only",
                                    id: "load-subtitles-input",
                                    r#type: "file",
                                    accept: ".srt,.vtt,.ass,.ssa,.smi,.sami,.lrc,text/plain",
                                    onchange: move |_| {
                                        spawn(async move {
                                            let mut eval = document::eval(r#"
                                                let el = document.getElementById("load-subtitles-input");
                                                if (el && el.files && el.files[0]) {
                                                    let file = el.files[0];
                                                    let ext = (file.name.split('.').pop() || '').toLowerCase();
                                                    let reader = new FileReader();
                                                    reader.onload = function(e) {
                                                        let raw = String(e.target.result || '').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
                                                        const fmtMs = (ms) => {
                                                            ms = Math.max(0, Math.round(ms));
                                                            const h = String(Math.floor(ms / 3600000)).padStart(2, '0');
                                                            const m = String(Math.floor((ms % 3600000) / 60000)).padStart(2, '0');
                                                            const s = String(Math.floor((ms % 60000) / 1000)).padStart(2, '0');
                                                            const r = String(ms % 1000).padStart(3, '0');
                                                            return `${h}:${m}:${s}.${r}`;
                                                        };
                                                        const assToVttTime = (t) => {
                                                            const m = t.trim().match(/^(\d+):(\d{2}):(\d{2})[.:](\d{1,3})$/);
                                                            if (!m) return null;
                                                            const h = m[1].padStart(2, '0');
                                                            const ms = m[4].length === 2 ? m[4] + '0' : m[4].padEnd(3, '0').slice(0, 3);
                                                            return `${h}:${m[2]}:${m[3]}.${ms}`;
                                                        };
                                                        let vtt = raw;
                                                        if (ext === 'vtt' || raw.trimStart().startsWith('WEBVTT')) {
                                                            vtt = raw.trimStart().startsWith('WEBVTT') ? raw : ('WEBVTT\n\n' + raw);
                                                        } else if (ext === 'ass' || ext === 'ssa') {
                                                            const cues = [];
                                                            let startIdx = 1, endIdx = 2, textIdx = 9, numFields = 10;
                                                            for (const line of raw.split('\n')) {
                                                                if (/^Format\s*:/i.test(line)) {
                                                                    const cols = line.slice(line.indexOf(':') + 1).split(',').map(c => c.trim().toLowerCase());
                                                                    if (cols.includes('start') && cols.includes('end') && cols.includes('text')) {
                                                                        startIdx = cols.indexOf('start');
                                                                        endIdx = cols.indexOf('end');
                                                                        textIdx = cols.indexOf('text');
                                                                        numFields = cols.length;
                                                                    }
                                                                } else if (/^Dialogue\s*:/i.test(line)) {
                                                                    const body = line.slice(line.indexOf(':') + 1);
                                                                    const parts = [];
                                                                    let cur = '', commas = 0;
                                                                    for (let i = 0; i < body.length; i++) {
                                                                        if (body[i] === ',' && commas < numFields - 1) {
                                                                            parts.push(cur); cur = ''; commas++;
                                                                        } else { cur += body[i]; }
                                                                    }
                                                                    parts.push(cur);
                                                                    const s = assToVttTime(parts[startIdx] || '');
                                                                    const en = assToVttTime(parts[endIdx] || '');
                                                                    const txt = (parts[textIdx] || '').replace(/\{[^}]*\}/g, '').replace(/\\N|\\n/g, '\n').replace(/\\h/g, ' ').trim();
                                                                    if (s && en && txt) cues.push(`${s} --> ${en}\n${txt}`);
                                                                }
                                                            }
                                                            vtt = 'WEBVTT\n\n' + cues.join('\n\n');
                                                        } else if (ext === 'smi' || ext === 'sami' || /<SAMI/i.test(raw)) {
                                                            const syncs = [];
                                                            const re = /<SYNC\s+Start\s*=\s*(\d+)[^>]*>([\s\S]*?)(?=<SYNC\s+Start\s*=|<\/BODY>|$)/gi;
                                                            let m;
                                                            while ((m = re.exec(raw)) !== null) {
                                                                const ms = parseInt(m[1], 10);
                                                                const txt = m[2]
                                                                    .replace(/<br\s*\/?>/gi, '\n')
                                                                    .replace(/<[^>]+>/g, '')
                                                                    .replace(/&nbsp;/gi, ' ')
                                                                    .replace(/&amp;/gi, '&')
                                                                    .replace(/&lt;/gi, '<')
                                                                    .replace(/&gt;/gi, '>')
                                                                    .replace(/&quot;/gi, '"')
                                                                    .trim();
                                                                syncs.push({ ms, txt });
                                                            }
                                                            const cues = [];
                                                            for (let i = 0; i < syncs.length; i++) {
                                                                if (!syncs[i].txt) continue;
                                                                const endMs = i + 1 < syncs.length ? syncs[i + 1].ms : syncs[i].ms + 4000;
                                                                if (endMs > syncs[i].ms) cues.push(`${fmtMs(syncs[i].ms)} --> ${fmtMs(endMs)}\n${syncs[i].txt}`);
                                                            }
                                                            vtt = 'WEBVTT\n\n' + cues.join('\n\n');
                                                        } else if (ext === 'lrc') {
                                                            const items = [];
                                                            for (const line of raw.split('\n')) {
                                                                const tags = [...line.matchAll(/\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]/g)];
                                                                if (!tags.length) continue;
                                                                const txt = line.replace(/\[[^\]]+\]/g, '').trim();
                                                                for (const t of tags) {
                                                                    const min = parseInt(t[1], 10), sec = parseInt(t[2], 10);
                                                                    const frac = t[3] ? (t[3].length === 2 ? parseInt(t[3], 10) * 10 : parseInt(t[3].padEnd(3, '0').slice(0, 3), 10)) : 0;
                                                                    items.push({ ms: min * 60000 + sec * 1000 + frac, txt });
                                                                }
                                                            }
                                                            items.sort((a, b) => a.ms - b.ms);
                                                            const cues = [];
                                                            for (let i = 0; i < items.length; i++) {
                                                                if (!items[i].txt) continue;
                                                                const endMs = i + 1 < items.length ? Math.max(items[i].ms + 500, items[i + 1].ms) : items[i].ms + 4000;
                                                                cues.push(`${fmtMs(items[i].ms)} --> ${fmtMs(endMs)}\n${items[i].txt}`);
                                                            }
                                                            vtt = 'WEBVTT\n\n' + cues.join('\n\n');
                                                        } else {
                                                            vtt = "WEBVTT\n\n" + raw.replace(/(\d{2}:\d{2}:\d{2}),(\d{3})/g, "$1.$2");
                                                        }
                                                        let blob = new Blob([vtt], { type: "text/vtt" });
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
                                                sub_visible.set(true);
                                                apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                            }
                                        });
                                    },
                                }

                            if !embedded_subtitles.read().is_empty() {
                                div { class: "stack-gap-sm", style: "margin-bottom: 10px;",
                                    span { class: "muted", style: "font-size: 0.78rem; padding: 0 4px;", "Built-in Video Subtitles" }
                                    for sub in embedded_subtitles.read().iter() {
                                        {
                                            let s_idx = sub.sub_index;
                                            let is_active = selected_sub_track() == Some(s_idx) && sub_visible();
                                            let title_lbl = if !sub.title.is_empty() {
                                                format!("{} ({})", sub.title, sub.language.to_uppercase())
                                            } else {
                                                format!("Subtitle {} — {} ({})", s_idx + 1, sub.language.to_uppercase(), sub.codec)
                                            };
                                            let vtt_url = if let Some(lid) = extract_local_stream_id(&url) {
                                                api.local_subtitle_vtt_url(&lid, s_idx)
                                            } else {
                                                api.media_subtitle_vtt_url(&filename, s_idx)
                                            };
                                            let lbl_for_track = title_lbl.clone();
                                            let srclang = if sub.language.is_empty() { "en".to_string() } else { sub.language.clone() };
                                            rsx! {
                                                label {
                                                    key: "emb-sub-{s_idx}",
                                                    class: "mx-sub-active-card",
                                                    input {
                                                        r#type: "checkbox",
                                                        checked: is_active,
                                                        onchange: move |e| {
                                                            let enable = e.checked();
                                                            if !enable {
                                                                selected_sub_track.set(None);
                                                                sub_visible.set(false);
                                                                spawn(async move {
                                                                    let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.querySelectorAll('track').forEach(t => { if (t.track) t.track.mode = 'disabled'; });");
                                                                });
                                                            } else {
                                                                selected_sub_track.set(Some(s_idx));
                                                                sub_filename.set(Some(lbl_for_track.clone()));
                                                                sub_visible.set(true);
                                                                let vurl_json = serde_json::to_string(&vtt_url).unwrap_or_else(|_| "\"\"".to_string());
                                                                let lbl_json = serde_json::to_string(&lbl_for_track).unwrap_or_else(|_| "\"Subtitles\"".to_string());
                                                                let lang_json = serde_json::to_string(&srclang).unwrap_or_else(|_| "\"en\"".to_string());
                                                                let sz = sub_size();
                                                                let col = sub_color();
                                                                let bg_op = sub_bg_opacity();
                                                                let outl = sub_outline();
                                                                let wt = sub_weight();
                                                                spawn(async move {
                                                                    let _ = document::eval(&format!(
                                                                        "(function(){{ \
                                                                            const v = document.querySelector('.player-video'); \
                                                                            if (!v) return; \
                                                                            v.querySelectorAll('track').forEach(t => t.remove()); \
                                                                            const t = document.createElement('track'); \
                                                                            t.kind = 'subtitles'; \
                                                                            t.label = {lbl_json}; \
                                                                            t.srclang = {lang_json}; \
                                                                            t.src = {vurl_json}; \
                                                                            t.default = true; \
                                                                            v.appendChild(t); \
                                                                            if (t.track) t.track.mode = 'showing'; \
                                                                        }})();"
                                                                    ));
                                                                    apply_sub_style(sz, col, bg_op, outl, wt);
                                                                });
                                                            }
                                                        },
                                                    }
                                                    span { class: "mx-sub-filename", "{title_lbl}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(sub_name) = sub_filename.read().clone() {
                                label { class: "mx-sub-active-card",
                                    input {
                                        r#type: "checkbox",
                                        checked: sub_visible(),
                                        aria_label: "Show loaded subtitle track",
                                        onchange: move |e| {
                                            let show = e.checked();
                                            sub_visible.set(show);
                                            let mode_js = if show { "showing" } else { "disabled" };
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "let v = document.querySelector('.player-video'); if (v) {{ v.querySelectorAll('track').forEach(t => {{ if (t.track) t.track.mode = '{mode_js}'; }}); }}"
                                                ));
                                            });
                                        },
                                    }
                                    span { class: "mx-sub-filename", "{sub_name}" }
                                }
                            }

                            button {
                                class: "mx-sheet-row mx-sheet-toggle",
                                r#type: "button",
                                aria_expanded: sub_settings_open(),
                                onclick: move |_| sub_settings_open.set(!sub_settings_open()),
                                span { class: "mx-sheet-row-left",
                                    Icon { kind: IconKind::Settings, size: 20 }
                                    span { "Settings" }
                                }
                                if sub_settings_open() {
                                    Icon { kind: IconKind::ChevronUp, size: 18 }
                                } else {
                                    Icon { kind: IconKind::ChevronDown, size: 18 }
                                }
                            }

                            if sub_settings_open() {
                                div { class: "mx-sub-settings-group",
                                    div { class: "mx-stepper-row",
                                        span { "Synchronization" }
                                        div { class: "mx-stepper",
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Decrease subtitle delay by 0.1 seconds",
                                                onclick: move |_| {
                                                    let n = (((sub_offset() - 0.1) * 10.0).round() / 10.0).max(-5.0);
                                                    sub_offset.set(n);
                                                    spawn(async move {
                                                        let _ = document::eval(&format!(
                                                            "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                        ));
                                                    });
                                                },
                                                Icon { kind: IconKind::Minus, size: 16 }
                                            }
                                            span { class: "mx-stepper-val", "{sub_offset():+0.1}s" }
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Increase subtitle delay by 0.1 seconds",
                                                onclick: move |_| {
                                                    let n = (((sub_offset() + 0.1) * 10.0).round() / 10.0).min(5.0);
                                                    sub_offset.set(n);
                                                    spawn(async move {
                                                        let _ = document::eval(&format!(
                                                            "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                        ));
                                                    });
                                                },
                                                Icon { kind: IconKind::Plus, size: 16 }
                                            }
                                        }
                                    }

                                    div { class: "mx-stepper-row",
                                        span { "Text size" }
                                        div { class: "mx-stepper",
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Decrease subtitle font size",
                                                onclick: move |_| {
                                                    let n = (sub_size() - 2).max(14);
                                                    sub_size.set(n);
                                                    apply_sub_style(n, sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                                },
                                                Icon { kind: IconKind::Minus, size: 16 }
                                            }
                                            span { class: "mx-stepper-val", "{sub_size()}px" }
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Increase subtitle font size",
                                                onclick: move |_| {
                                                    let n = (sub_size() + 2).min(40);
                                                    sub_size.set(n);
                                                    apply_sub_style(n, sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                                },
                                                Icon { kind: IconKind::Plus, size: 16 }
                                            }
                                        }
                                    }

                                    button {
                                        class: "mx-sheet-row mx-sheet-toggle",
                                        r#type: "button",
                                        aria_expanded: sub_custom_open(),
                                        onclick: move |_| sub_custom_open.set(!sub_custom_open()),
                                        span { "Customization" }
                                        if sub_custom_open() {
                                            Icon { kind: IconKind::ChevronUp, size: 16 }
                                        } else {
                                            Icon { kind: IconKind::ChevronDown, size: 16 }
                                        }
                                    }

                                    if sub_custom_open() {
                                        div { class: "mx-sub-custom-panel",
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
                        }
                    }
                }
            }

            // Image 3: Select Decoder Radio Dialog
            if drawer() == Some("decoder") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "mx-decoder-dialog",
                        role: "dialog",
                        aria_modal: "true",
                        aria_labelledby: "mx-decoder-heading",
                        onclick: move |e| e.stop_propagation(),
                        h3 { id: "mx-decoder-heading", class: "mx-decoder-title", "Select decoder" }
                        div { class: "mx-decoder-options", role: "radiogroup", aria_label: "Decoder mode",
                            for (code, label, desc) in [
                                ("HW", "HW decoder", "System hardware HTML5 playback"),
                                ("HW+", "HW+ decoder", "Adds contrast & clarity filter"),
                                ("SW", "SW decoder", "Standard compatibility mode"),
                            ] {
                                {
                                    let is_selected = hw_mode() == code;
                                    rsx! {
                                        button {
                                            key: "dec-{code}",
                                            class: if is_selected { "mx-radio-row selected" } else { "mx-radio-row" },
                                            r#type: "button",
                                            role: "radio",
                                            "aria-checked": if is_selected { "true" } else { "false" },
                                            onclick: move |_| {
                                                hw_mode.set(code);
                                                drawer.set(None);
                                            },
                                            span { class: "mx-radio-ring",
                                                if is_selected {
                                                    span { class: "mx-radio-dot" }
                                                }
                                            }
                                            span { class: "mx-radio-text",
                                                span { class: "mx-radio-label", "{label}" }
                                                span { class: "mx-radio-desc", "{desc}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        p { class: "mx-decoder-note",
                            "WebView plays via the OS HTML5 video decoder; HW+ applies an image enhancement filter."
                        }
                    }
                }
            }

            // Image 5 Overflow Menu Sheet (holds Cast, Movie Party, Seekbar Style, Queue, Trim, Info, Keys, Toggles)
            if drawer() == Some("overflow") {
                div {
                    class: "mx-side-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "mx-side-sheet",
                        role: "dialog",
                        aria_modal: "true",
                        aria_label: "More player options",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "mx-side-header",
                            h4 { "Options" }
                            button {
                                class: "mx-icon-btn",
                                r#type: "button",
                                aria_label: "Close options menu",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 18 }
                            }
                        }
                        div { class: "mx-side-body",
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("seek_theme")),
                                Icon { kind: IconKind::Sliders, size: 19 }
                                span { "Seekbar Style (Bar / F1 / Bus / Photo)" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("audio_eq")),
                                Icon { kind: IconKind::Volume, size: 19 }
                                span { "Audio, 200% Boost & EQ" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("aspect")),
                                Icon { kind: IconKind::AspectRatio, size: 19 }
                                span { "Aspect Ratio Preview" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("queue")),
                                Icon { kind: IconKind::Playlist, size: 19 }
                                span { "Queue ({queue.read().len()})" }
                            }
                            if !is_local {
                                button {
                                    class: if normal_cast_info.read().is_some() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                    r#type: "button",
                                    onclick: {
                                        let api = api.clone();
                                        let fn_cast = filename.clone();
                                        move |_| {
                                            drawer.set(Some("wireless_cast"));
                                            if normal_cast_info.read().is_none() {
                                                let api = api.clone();
                                                let fn_c = fn_cast.clone();
                                                normal_cast_busy.set(true);
                                                spawn(async move {
                                                    match api.enable_normal_stream(&fn_c).await {
                                                        Ok(res) => normal_cast_info.set(Some(res)),
                                                        Err(e) => toast.error(e),
                                                    }
                                                    normal_cast_busy.set(false);
                                                });
                                            }
                                        }
                                    },
                                    Icon { kind: IconKind::Cast, size: 19 }
                                    span { "Wireless Cast" }
                                }
                                button {
                                    class: if active_party.read().is_some() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                    r#type: "button",
                                    onclick: move |_| drawer.set(Some("movie_party")),
                                    Icon { kind: IconKind::Share, size: 19 }
                                    span {
                                        if let Some(p) = active_party.read().as_ref() {
                                            "Movie Party #{p.party_id}"
                                        } else {
                                            "Host Movie Party"
                                        }
                                    }
                                }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("trim")),
                                Icon { kind: IconKind::Scissors, size: 19 }
                                span { "Clip Trim" }
                            }
                            div { class: "mx-sheet-divider" }
                            button {
                                class: if repeat_mode() != "off" { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| {
                                    let nxt = match repeat_mode().as_str() {
                                        "off" => "all",
                                        "all" => "one",
                                        _ => "off",
                                    };
                                    repeat_mode.set(nxt.to_string());
                                },
                                Icon { kind: IconKind::Repeat, size: 19 }
                                span {
                                    match repeat_mode().as_str() {
                                        "all" => "Repeat: All",
                                        "one" => "Repeat: One",
                                        _ => "Repeat: Off",
                                    }
                                }
                            }
                            button {
                                class: if is_shuffle() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| is_shuffle.set(!is_shuffle()),
                                Icon { kind: IconKind::Shuffle, size: 19 }
                                span { if is_shuffle() { "Shuffle: On" } else { "Shuffle: Off" } }
                            }
                            button {
                                class: if mirror_mode() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| mirror_mode.set(!mirror_mode()),
                                Icon { kind: IconKind::FlipHorizontal, size: 19 }
                                span { if mirror_mode() { "Mirror: On" } else { "Mirror: Off" } }
                            }
                            button {
                                class: if night_mode() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| night_mode.set(!night_mode()),
                                Icon { kind: IconKind::Moon, size: 19 }
                                span { if night_mode() { "Night Mode: On" } else { "Night Mode: Off" } }
                            }
                            div { class: "mx-sheet-divider" }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("details")),
                                Icon { kind: IconKind::InfoCircle, size: 19 }
                                span { "Media Info" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("shortcuts")),
                                Icon { kind: IconKind::Keyboard, size: 19 }
                                span { "Keyboard Shortcuts" }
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
                            // Built-In Audio Track Dropdown (DTS, Dolby Atmos E-AC3, AC3, TrueHD, AAC, FLAC, OPUS)
                            div { class: "stack-gap-sm",
                                label { class: "label", "Audio Track" }
                                if !audio_tracks.read().is_empty() {
                                    div { class: "stack-gap-sm",
                                        {
                                            let tracks_snapshot = audio_tracks.read().clone();
                                            let track_count = tracks_snapshot.len();
                                            let current_val = if is_muted() {
                                                "-1".to_string()
                                            } else {
                                                selected_audio_track()
                                                    .map(|i| i.to_string())
                                                    .unwrap_or_else(|| "0".to_string())
                                            };
                                            let vol_pct = volume();
                                            let is_html5_mode = html5_audio_tracks_mode();
                                            rsx! {
                                                select {
                                                    class: "field-input",
                                                    value: "{current_val}",
                                                    onchange: move |e| {
                                                        let val = e.value();
                                                        if val == "-1" {
                                                            is_muted.set(true);
                                                            spawn(async move {
                                                                let _ = document::eval(&format!(
                                                                    "let a = document.getElementById('theatre-alt-audio'); \
                                                                     if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) {{ \
                                                                         window.__fastmojo_player.syncAltAudio(!!(a && a.getAttribute('src')), true, {vol_pct}); \
                                                                     }} else {{ \
                                                                         let v = document.querySelector('.player-video'); if (v) v.muted = true; \
                                                                     }}"
                                                                ));
                                                            });
                                                            toast.info("Audio disabled (muted)");
                                                        } else if let Ok(idx) = val.parse::<usize>() {
                                                            if is_html5_mode {
                                                                is_muted.set(false);
                                                                alt_audio_failed.set(false);
                                                                selected_audio_track.set(Some(idx));
                                                                spawn(async move {
                                                                    let _ = document::eval(&format!(
                                                                        "let v = document.querySelector('.player-video'); \
                                                                         if (v) {{ \
                                                                             v.muted = false; \
                                                                             if (v.audioTracks) {{ \
                                                                                 for (let i = 0; i < v.audioTracks.length; i++) {{ \
                                                                                     v.audioTracks[i].enabled = (i === {idx}); \
                                                                                 }} \
                                                                             }} \
                                                                         }}"
                                                                    ));
                                                                });
                                                            } else {
                                                                spawn(async move {
                                                                    let mut ev = document::eval(
                                                                        "try { \
                                                                            const v = document.querySelector('.player-video'); \
                                                                            dioxus.send(v && isFinite(v.currentTime) ? String(v.currentTime) : '0'); \
                                                                        } catch (_) { dioxus.send('0'); }"
                                                                    );
                                                                    let cur_pos = ev
                                                                        .recv::<String>()
                                                                        .await
                                                                        .ok()
                                                                        .and_then(|s| s.trim().parse::<f64>().ok())
                                                                        .unwrap_or(0.0)
                                                                        .max(0.0);
                                                                    is_muted.set(false);
                                                                    alt_audio_failed.set(false);
                                                                    alt_start_sec.set(cur_pos);
                                                                    alt_stream_nonce.set(alt_stream_nonce() + 1);
                                                                    selected_audio_track.set(Some(idx));
                                                                });
                                                            }
                                                            toast.success(format!("Switched to Audio Track {}", idx + 1));
                                                        }
                                                    },
                                                    for tr in tracks_snapshot.iter() {
                                                        {
                                                            let idx = tr.audio_index;
                                                            let ch_lbl = match tr.channels {
                                                                8 => " 7.1".to_string(),
                                                                6 => " 5.1".to_string(),
                                                                2 => " 2.0".to_string(),
                                                                c if c > 0 => format!(" {c}ch"),
                                                                _ => String::new(),
                                                            };
                                                            let kbps = tr
                                                                .bit_rate
                                                                .map(|b| format!(" · {} kbps", b / 1000))
                                                                .unwrap_or_default();
                                                            let lang_lbl = if tr.language.trim().is_empty() {
                                                                "UND".to_string()
                                                            } else {
                                                                tr.language.trim().to_uppercase()
                                                            };
                                                            let codec_lbl = tr.codec.trim().to_uppercase();
                                                            let opt_label = if tr.title.trim().is_empty() {
                                                                format!(
                                                                    "Track {} · {lang_lbl} [{codec_lbl}{ch_lbl}{kbps}]",
                                                                    idx + 1
                                                                )
                                                            } else {
                                                                format!(
                                                                    "Track {} · {lang_lbl} — {} [{codec_lbl}{ch_lbl}{kbps}]",
                                                                    idx + 1,
                                                                    tr.title.trim()
                                                                )
                                                            };
                                                            rsx! {
                                                                option {
                                                                    key: "eq-aud-opt-{idx}",
                                                                    value: "{idx}",
                                                                    "{opt_label}"
                                                                }
                                                            }
                                                        }
                                                    }
                                                    option { value: "-1", "Disable (Mute Audio)" }
                                                }
                                                span { class: "muted",
                                                    "Detected {track_count} track(s) · Supports DTS, Dolby Atmos (E-AC3), AC3, TrueHD, AAC, FLAC, OPUS"
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    div { class: "transfer-alert info",
                                        span { "No selectable audio tracks found for this stream yet (open files via Play Local / Folders for full DTS & Dolby Atmos MKV track switching, or open in Native Player). " }
                                        button {
                                            class: "button primary sm",
                                            r#type: "button",
                                            style: "margin-top: 6px;",
                                            onclick: move |_| {
                                                drawer.set(None);
                                                spawn(async move {
                                                    let mut ev = document::eval(
                                                        "try { \
                                                            const v = document.querySelector('.player-video'); \
                                                            const rawSrc = v ? (v.currentSrc || v.src || '') : ''; \
                                                            const pos = v ? (v.currentTime || 0) : 0; \
                                                            const msg = JSON.stringify({ type: 'native_player_open', url: rawSrc, positionSec: pos }); \
                                                            if (window.FastMojoNative && rawSrc) { if (v) v.pause(); window.FastMojoNative.postMessage(msg); dioxus.send('OK'); return; } \
                                                            if (window.ipc && window.ipc.postMessage && rawSrc) { if (v) v.pause(); window.ipc.postMessage(msg); dioxus.send('OK'); return; } \
                                                            dioxus.send('WEB'); \
                                                        } catch (_) { dioxus.send('ERR'); }"
                                                    );
                                                    if let Ok("OK") = ev.recv::<String>().await.as_deref() {
                                                        toast.success("Launched Native Player");
                                                    } else {
                                                        toast.info("Open video via Play Local / Folders in the app or use the Native button");
                                                    }
                                                });
                                            },
                                            "Open in Native Player (ExoPlayer / libmpv)"
                                        }
                                    }
                                }
                            }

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
                                                    set_player_volume(val as u32);
                                                });
                                            }
                                        },
                                    }
                                    span {
                                        class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                        style: "font-size: 0.95rem;",
                                        if volume() > 100.0 {
                                            "{volume():.0}% BOOST"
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

            // Lossless FFmpeg Clip Trim Modal
            if drawer() == Some("trim") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "✂️ Lossless Clip Trim (FFmpeg)" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            if item.is_local {
                                p { class: "status-text",
                                    "Zero-upload local streams live in browser memory only. Upload the file to the server library first to trim with FFmpeg."
                                }
                            } else {
                                div { class: "trim-grid",
                                    div { class: "pdf-field",
                                        label { class: "label", "In Point (sec)" }
                                        div { class: "pdf-inline-row",
                                            input {
                                                class: "input xs",
                                                r#type: "number",
                                                step: "0.1",
                                                min: "0",
                                                value: "{trim_start():.1}",
                                                oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { trim_start.set(v.max(0.0)); },
                                            }
                                            button {
                                                class: "button secondary sm",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        let mut ev = document::eval(
                                                            "const el = document.querySelector('.player-video, .player-audio-bar');
                                                             dioxus.send(el ? el.currentTime : null);"
                                                        );
                                                        if let Ok(Some(t)) = ev.recv::<Option<f64>>().await {
                                                            trim_start.set((t * 10.0).round() / 10.0);
                                                        }
                                                    });
                                                },
                                                "Set In (Now)"
                                            }
                                        }
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Out Point (sec)" }
                                        div { class: "pdf-inline-row",
                                            input {
                                                class: "input xs",
                                                r#type: "number",
                                                step: "0.1",
                                                min: "0.1",
                                                value: "{trim_end():.1}",
                                                oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { trim_end.set(v.max(0.1)); },
                                            }
                                            button {
                                                class: "button secondary sm",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        let mut ev = document::eval(
                                                            "const el = document.querySelector('.player-video, .player-audio-bar');
                                                             dioxus.send(el ? el.currentTime : null);"
                                                        );
                                                        if let Ok(Some(t)) = ev.recv::<Option<f64>>().await {
                                                            trim_end.set((t * 10.0).round() / 10.0);
                                                        }
                                                    });
                                                },
                                                "Set Out (Now)"
                                            }
                                        }
                                    }
                                }
                                div { class: "pdf-field", style: "margin-top: 10px;",
                                    label { class: "label", "Clip Filename (Optional)" }
                                    input {
                                        class: "input xs",
                                        placeholder: "Auto-named from timestamps",
                                        value: "{trim_name}",
                                        oninput: move |e| trim_name.set(e.value()),
                                    }
                                }
                                div { class: "pdf-inline-row", style: "margin-top: 12px;",
                                    button {
                                        class: "button primary sm",
                                        disabled: trim_busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let fname = filename.clone();
                                            let src_url = url.clone();
                                            let ts = toast.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let fname = fname.clone();
                                                let area = if src_url.contains("/api/convert/download/") { "converted" } else { "uploads" };
                                                let s = trim_start();
                                                let e = trim_end();
                                                let outn = trim_name();
                                                let mut ts = ts.clone();
                                                trim_busy.set(true);
                                                spawn(async move {
                                                    match api.trim_media(&fname, area, s, e, &outn).await {
                                                        Ok(res) if res.success => {
                                                            let out = res.filename.unwrap_or_default();
                                                            trim_result.set(Some(out.clone()));
                                                            ts.success(format!("Exported clip: {out}"));
                                                        }
                                                        Ok(res) => ts.error(res.error.unwrap_or_else(|| "Trim failed".to_string())),
                                                        Err(err) => ts.error(err),
                                                    }
                                                    trim_busy.set(false);
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Split, size: 14 }
                                        span { if trim_busy() { "Trimming…" } else { "Export Lossless Clip" } }
                                    }
                                    if let Some(ref clip_name) = *trim_result.read() {
                                        a {
                                            class: "dl-btn button sm",
                                            href: "{api.convert_download_url(clip_name)}",
                                            download: "{clip_name}",
                                            Icon { kind: IconKind::Download, size: 14 }
                                            span { "Download {clip_name}" }
                                        }
                                    }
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
                                span { "âŒ¨ï¸ Keyboard Shortcuts" }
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
                                    tr { td { kbd { "â†" } " / " kbd { "â†’" } } td { "Seek Â±5 seconds" } }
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
                                span { "â„¹ï¸ Stream & File Details" }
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
                                        span { class: "stream-tag-server",
                                        Icon { kind: IconKind::Server, size: 14 }
                                        span { " Workspace Cloud Storage" }
                                    }
                                    }
                                }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Aspect Ratio:" }
                                span { style: "color: #fff;", "📐 {aspect_ratio()}" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Decoder Mode:" }
                                span { style: "color: #fff;", "{hw_mode()} (System HTML5 Decoder)" }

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

            // File Metadata Info Drawer (Windows 11 Photos Style)
            if drawer() == Some("info") {
                {
                    let location_display = item.path.clone().unwrap_or_else(|| {
                        if is_local {
                            format!("Local device • {filename}")
                        } else {
                            url.clone()
                        }
                    });
                    let loc_copy_btn = location_display.clone();
                    let loc_copy_link = location_display.clone();
                    let raw_tab_url = url.clone();
                    let save_url = url.clone();
                    let save_name = filename.clone();
                    let rename_old_btn = filename.clone();
                    let rename_old_key = filename.clone();
                    let rename_init_name = filename.clone();
                    let dpi_badge = item.dpi.map(|d| format!("{d} dpi"));
                    let bit_badge = item.bit_depth.map(|b| format!("{b} bit"));

                    rsx! {
                        div {
                            class: "photo-info-backdrop",
                            onclick: move |_| drawer.set(None),
                            aside {
                                class: "photo-info-panel",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "photo-info-header",
                                    h4 { "Info" }
                                    button {
                                        class: "icon-button sm",
                                        title: "Close Info",
                                        onclick: move |_| drawer.set(None),
                                        Icon { kind: IconKind::Close, size: 16 }
                                    }
                                }

                                // Top 4 quick-action strip matching Windows Photos Info bar
                                div { class: "photo-info-actions",
                                    button {
                                        class: "photo-info-action-tile",
                                        title: "Toggle image adjustments & filters",
                                        onclick: move |_| {
                                            photo_edit_open.set(true);
                                            drawer.set(None);
                                        },
                                        Icon { kind: IconKind::Edit, size: 18 }
                                        span { "Resize / Edit" }
                                    }
                                    button {
                                        class: "photo-info-action-tile",
                                        title: "Copy file path to clipboard",
                                        onclick: move |_| {
                                            let path_txt = loc_copy_btn.clone();
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "navigator.clipboard && navigator.clipboard.writeText({path_txt:?}).catch(function(){{}});"
                                                ));
                                            });
                                            toast.success("Path copied to clipboard");
                                        },
                                        Icon { kind: IconKind::Link, size: 18 }
                                        span { "Copy Path" }
                                    }
                                    button {
                                        class: "photo-info-action-tile",
                                        title: "Open raw image in new browser tab",
                                        onclick: move |_| {
                                            let t = raw_tab_url.clone();
                                            spawn(async move {
                                                let _ = document::eval(&format!("window.open({t:?}, '_blank');"));
                                            });
                                        },
                                        Icon { kind: IconKind::Eye, size: 18 }
                                        span { "Inspect" }
                                    }
                                    a {
                                        class: "photo-info-action-tile",
                                        href: "{save_url}",
                                        download: "{save_name}",
                                        title: "Download image copy",
                                        Icon { kind: IconKind::Download, size: 18 }
                                        span { "Save Copy" }
                                    }
                                }

                                div { class: "photo-info-divider" }

                                div { class: "photo-info-body",
                                    // File name with inline rename
                                    div { class: "photo-info-section",
                                        div { class: "photo-info-row-head",
                                            span { class: "photo-info-label", "File name" }
                                            if !renaming_info() {
                                                button {
                                                    class: "photo-info-edit-btn",
                                                    title: "Rename file",
                                                    onclick: move |_| {
                                                        rename_draft.set(rename_init_name.clone());
                                                        renaming_info.set(true);
                                                    },
                                                    Icon { kind: IconKind::Edit, size: 14 }
                                                }
                                            }
                                        }
                                        if renaming_info() {
                                            div { class: "photo-info-rename-row",
                                                input {
                                                    class: "input photo-info-rename-input",
                                                    value: "{rename_draft}",
                                                    autofocus: true,
                                                    oninput: move |e| rename_draft.set(e.value()),
                                                    onkeydown: move |e| {
                                                        if e.key() == Key::Enter {
                                                            let next_n = rename_draft.read().trim().to_string();
                                                            if !next_n.is_empty() && next_n != rename_old_key {
                                                                on_rename.call((rename_old_key.clone(), next_n));
                                                            }
                                                            renaming_info.set(false);
                                                        } else if e.key() == Key::Escape {
                                                            renaming_info.set(false);
                                                        }
                                                    },
                                                }
                                                button {
                                                    class: "icon-button sm",
                                                    title: "Save new filename",
                                                    onclick: move |_| {
                                                        let next_n = rename_draft.read().trim().to_string();
                                                        if !next_n.is_empty() && next_n != rename_old_btn {
                                                            on_rename.call((rename_old_btn.clone(), next_n));
                                                        }
                                                        renaming_info.set(false);
                                                    },
                                                    Icon { kind: IconKind::Check, size: 14 }
                                                }
                                                button {
                                                    class: "icon-button sm",
                                                    title: "Cancel rename",
                                                    onclick: move |_| renaming_info.set(false),
                                                    Icon { kind: IconKind::Close, size: 14 }
                                                }
                                            }
                                        } else {
                                            p { class: "photo-info-value", "{filename}" }
                                        }
                                    }

                                    // Date and time
                                    div { class: "photo-info-section",
                                        span { class: "photo-info-label", "Date and time" }
                                        p { class: "photo-info-value", "{photo_date_str}" }
                                        if !photo_time_str.read().is_empty() {
                                            p { class: "photo-info-sub", "{photo_time_str}" }
                                        }
                                    }

                                    // Size info
                                    div { class: "photo-info-section",
                                        span { class: "photo-info-label", "Size info" }
                                        p { class: "photo-info-value", "{photo_dims}" }
                                        div { class: "photo-info-sub-specs",
                                            span { "{size_badge_text}" }
                                            if let Some(d) = dpi_badge {
                                                span { "{d}" }
                                            }
                                            if let Some(b) = bit_badge {
                                                span { "{b}" }
                                            }
                                            span { "{ext_badge_text}" }
                                        }
                                    }

                                    // Source and folder location
                                    div { class: "photo-info-section",
                                        span { class: "photo-info-label", "Source and folder location" }
                                        p { class: "photo-info-sub",
                                            if is_local { "This Device (Zero Upload)" } else { "FastMojo Server Uploads" }
                                        }
                                        button {
                                            class: "photo-info-path-link",
                                            title: "Click to copy path",
                                            onclick: move |_| {
                                                let p = loc_copy_link.clone();
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "navigator.clipboard && navigator.clipboard.writeText({p:?}).catch(function(){{}});"
                                                    ));
                                                });
                                                toast.success("Location copied");
                                            },
                                            "{location_display}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Drawers & Modals
            if drawer() == Some("wireless_cast") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal party-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::ArrowUpRight, size: 17 }
                                span { "Cast to Device" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            if normal_cast_busy() {
                                p { class: "muted", "Checking Wi-Fi stream & nearby renderers…" }
                            } else {
                                p { class: "muted", style: "margin-top: 0;",
                                    "Find a TV or wireless display on your Wi-Fi and start playing directly (no QR/OTP required). Use Movie Party when you want QR or 6-digit OTP access control."
                                }
                                div { class: "party-actions-row",
                                    button {
                                        class: "button primary sm",
                                        onclick: move |_| {
                                            let mut toast = toast;
                                            spawn(async move {
                                                let mut ev = document::eval(
                                                    r#"(async function() {
                                                        try {
                                                            const v = document.querySelector('.player-video');
                                                            if (v && v.remote && typeof v.remote.prompt === 'function') {
                                                                await v.remote.prompt();
                                                                dioxus.send('OK');
                                                            } else {
                                                                dioxus.send('NO_REMOTE');
                                                            }
                                                        } catch (_) {
                                                            dioxus.send('CANCEL');
                                                        }
                                                    })();"#
                                                );
                                                match ev.recv::<String>().await.as_deref() {
                                                    Ok("OK") => toast.success("Connected to nearby display"),
                                                    Ok("NO_REMOTE") => toast.info("No wireless renderer found in this window — copy the stream link below on your TV/phone browser, or press Win+K on Windows."),
                                                    _ => {}
                                                }
                                            });
                                        },
                                        "Find Nearby Device"
                                    }
                                    button {
                                        class: if projector_mode() { "button primary sm" } else { "button secondary sm" },
                                        onclick: {
                                            let api = api.clone();
                                            move |_| {
                                                let next = !projector_mode();
                                                let api = api.clone();
                                                projector_mode.set(next);
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "let v = document.querySelector('.player-video'); if (v) {{ v.muted = {next}; v.style.opacity = {}; }}",
                                                        if next { "'0.06'" } else { "'1'" }
                                                    ));
                                                    let _ = api.set_projector_mode(next).await;
                                                });
                                            }
                                        },
                                        if projector_mode() { "Projector Silent: ON" } else { "Projector Silent" }
                                    }
                                    if normal_cast_info.read().is_some() {
                                        button {
                                            class: "button danger sm",
                                            onclick: {
                                                let api = api.clone();
                                                let fn_stop = filename.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let fn_s = fn_stop.clone();
                                                    normal_cast_info.set(None);
                                                    projector_mode.set(false);
                                                    drawer.set(None);
                                                    spawn(async move {
                                                        let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                        let _ = api.disable_normal_stream(&fn_s).await;
                                                        let _ = api.set_projector_mode(false).await;
                                                    });
                                                    toast.info("Casting stopped");
                                                }
                                            },
                                            "Stop Casting"
                                        }
                                    }
                                }
                                if let Some(cast) = normal_cast_info.read().clone() {
                                    div { class: "party-link-box", style: "margin-top: 12px;",
                                        code { "{cast.watch_url}" }
                                        button {
                                            class: "button secondary sm",
                                            onclick: {
                                                let u = cast.watch_url.clone();
                                                move |_| {
                                                    let u = u.clone();
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("navigator.clipboard && navigator.clipboard.writeText({u:?}).catch(function(){{}});"));
                                                    });
                                                    toast.success("Stream URL copied");
                                                }
                                            },
                                            "Copy Link"
                                        }
                                    }
                                    p { class: "muted", style: "font-size: 0.78rem; margin-top: 6px;",
                                        "Direct Wi-Fi link — open on any Smart TV or phone browser on the same network (no sign-in)."
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if drawer() == Some("movie_party") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal party-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { class: "live-dot-red" }
                                span { "Movie Party" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            if let Some(party) = active_party.read().clone() {
                                {
                                    let rem = party_join_rem();
                                    let mins = rem / 60;
                                    let secs = rem % 60;
                                    let is_qr = party_auth_mode() == "qr";
                                    let share_url = if is_qr { party.qr_url.clone() } else { party.otp_url.clone() };
                                    let invite_text = if is_qr {
                                        format!("Join my FastMojoApp Movie Party for {} (5-min link): {}", party.filename, party.qr_url)
                                    } else {
                                        format!("Join my FastMojoApp Movie Party for {}: {}  |  6-digit OTP (5-min validity): {}", party.filename, party.otp_url, party.otp)
                                    };
                                    let wa_href = format!("https://wa.me/?text={}", crate::api::encode_uri_component(&invite_text));
                                    let tg_href = format!(
                                        "https://t.me/share/url?url={}&text={}",
                                        crate::api::encode_uri_component(&share_url),
                                        crate::api::encode_uri_component(&invite_text)
                                    );
                                    let arattai_txt = invite_text.clone();
                                    let arattai_url = share_url.clone();
                                    let copy_txt = invite_text.clone();
                                    let api_mode = api.clone();
                                    let pid_mode = party.party_id.clone();
                                    let hsec_mode = party.host_secret.clone();

                                    rsx! {
                                        div { class: "party-status-strip",
                                            span { class: "party-id-pill", "Room #{party.party_id}" }
                                            span { class: "party-timer-pill",
                                                if rem > 0 { "Join valid {mins:02}:{secs:02}" } else { "Join window closed (watching continues)" }
                                            }
                                            span { class: "party-viewers-pill", "{party_viewers()} guests" }
                                        }

                                        div { class: "segmented-control", style: "margin: 10px 0;",
                                            button {
                                                class: if is_qr { "selected" } else { "" },
                                                onclick: {
                                                    let api = api_mode.clone();
                                                    let pid = pid_mode.clone();
                                                    let hs = hsec_mode.clone();
                                                    move |_| {
                                                        party_auth_mode.set("qr".to_string());
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        spawn(async move {
                                                            let _ = api.control_party(&pid, &hs, "auth_mode", None, None, None, None, None, Some("qr")).await;
                                                        });
                                                    }
                                                },
                                                "QR Code Mode"
                                            }
                                            button {
                                                class: if !is_qr { "selected" } else { "" },
                                                onclick: {
                                                    let api = api_mode.clone();
                                                    let pid = pid_mode.clone();
                                                    let hs = hsec_mode.clone();
                                                    move |_| {
                                                        party_auth_mode.set("otp".to_string());
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        spawn(async move {
                                                            let _ = api.control_party(&pid, &hs, "auth_mode", None, None, None, None, None, Some("otp")).await;
                                                        });
                                                    }
                                                },
                                                "6-Digit OTP Mode"
                                            }
                                        }

                                        if is_qr {
                                            div { class: "party-qr-wrap",
                                                div { class: "party-qr-box", dangerous_inner_html: "{party.qr_svg}" }
                                                p { class: "muted", "Guest scans once within 5 min. Only host controls Play/Pause/Seek." }
                                            }
                                        } else {
                                            div { class: "party-otp-display",
                                                span { class: "muted", "Share Party Link + 6-Digit OTP (valid 5 min)" }
                                                div { class: "party-otp-digits", "{party.otp}" }
                                                code { "{party.otp_url}" }
                                            }
                                        }

                                        div { class: "share-section-title", "Share Movie Party via" }
                                        div { class: "party-share-row",
                                            a {
                                                class: "party-social-btn wa",
                                                href: "{wa_href}",
                                                target: "_blank",
                                                rel: "noopener noreferrer",
                                                "WhatsApp"
                                            }
                                            a {
                                                class: "party-social-btn tg",
                                                href: "{tg_href}",
                                                target: "_blank",
                                                rel: "noopener noreferrer",
                                                "Telegram"
                                            }
                                            button {
                                                class: "party-social-btn arattai",
                                                onclick: move |_| {
                                                    let t = arattai_txt.clone();
                                                    let u = arattai_url.clone();
                                                    let mut toast = toast;
                                                    spawn(async move {
                                                        let mut ev = document::eval(&format!(
                                                            r#"(async function() {{
                                                                try {{
                                                                    if (navigator.clipboard) await navigator.clipboard.writeText({t:?});
                                                                    if (navigator.share) {{
                                                                        await navigator.share({{ title: 'FastMojoApp Movie Party', text: {t:?}, url: {u:?} }});
                                                                        dioxus.send('SHARED');
                                                                    }} else {{
                                                                        dioxus.send('COPIED');
                                                                    }}
                                                                }} catch (_) {{
                                                                    dioxus.send('COPIED');
                                                                }}
                                                            }})();"#
                                                        ));
                                                        if let Ok(st) = ev.recv::<String>().await {
                                                            if st == "COPIED" {
                                                                toast.success("Invite copied! Paste in Arattai to send.");
                                                            }
                                                        }
                                                    });
                                                },
                                                "Arattai"
                                            }
                                            button {
                                                class: "party-social-btn",
                                                onclick: move |_| {
                                                    let t = copy_txt.clone();
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("navigator.clipboard && navigator.clipboard.writeText({t:?}).catch(function(){{}});"));
                                                    });
                                                    toast.success("Party invite copied");
                                                },
                                                "Copy Invite"
                                            }
                                        }

                                        div { class: "party-actions-row", style: "margin-top: 12px;",
                                            button {
                                                class: if projector_mode() { "button primary sm" } else { "button secondary sm" },
                                                onclick: {
                                                    let api = api.clone();
                                                    let pid = party.party_id.clone();
                                                    let hs = party.host_secret.clone();
                                                    move |_| {
                                                        let next = !projector_mode();
                                                        projector_mode.set(next);
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        spawn(async move {
                                                            let _ = document::eval(&format!(
                                                                "let v = document.querySelector('.player-video'); if (v) {{ v.muted = {next}; v.style.opacity = {}; }}",
                                                                if next { "'0.06'" } else { "'1'" }
                                                            ));
                                                            let _ = api.control_party(&pid, &hs, "projector", None, None, None, None, Some(next), None).await;
                                                        });
                                                    }
                                                },
                                                if projector_mode() { "Projector Silent: ON" } else { "Projector Mode (Silent Background)" }
                                            }
                                            button {
                                                class: "button danger sm",
                                                onclick: {
                                                    let api = api.clone();
                                                    let pid = party.party_id.clone();
                                                    let hs = party.host_secret.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        active_party.set(None);
                                                        projector_mode.set(false);
                                                        drawer.set(None);
                                                        spawn(async move {
                                                            let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                            let _ = api.control_party(&pid, &hs, "stop", None, None, None, None, Some(false), None).await;
                                                            let _ = api.set_projector_mode(false).await;
                                                        });
                                                        toast.info("Movie Party stopped; Windows sleep restored.");
                                                    }
                                                },
                                                "Stop Streaming"
                                            }
                                        }
                                    }
                                }
                            } else {
                                div { class: "stack-gap-sm",
                                    p { class: "muted",
                                        "Create a host-controlled Movie Party. Guests join within 5 minutes via QR Code or 6-digit OTP and stay synced with your YouTube-style LIVE bar."
                                    }
                                    label { class: "field-label", "Authentication Mode" }
                                    div { class: "segmented-control",
                                        button {
                                            class: if party_auth_mode() == "qr" { "selected" } else { "" },
                                            onclick: move |_| party_auth_mode.set("qr".to_string()),
                                            "QR Code (5 min)"
                                        }
                                        button {
                                            class: if party_auth_mode() == "otp" { "selected" } else { "" },
                                            onclick: move |_| party_auth_mode.set("otp".to_string()),
                                            "6-Digit OTP (5 min)"
                                        }
                                    }
                                    div { class: "setting-row", style: "margin-top: 8px;",
                                        div {
                                            strong { "Projector Mode (Silent Background)" }
                                            p { class: "muted", "Silence PC audio/video & keep Windows awake while TV/guests watch." }
                                        }
                                        button {
                                            class: if projector_mode() { "button primary sm" } else { "button secondary sm" },
                                            onclick: move |_| projector_mode.set(!projector_mode()),
                                            if projector_mode() { "Enabled" } else { "Off" }
                                        }
                                    }
                                    button {
                                        class: "button primary",
                                        style: "margin-top: 10px; width: 100%; justify-content: center;",
                                        disabled: party_busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let fn_p = filename.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let fn_p = fn_p.clone();
                                                let mode = party_auth_mode();
                                                let proj = projector_mode();
                                                let track = selected_audio_track().unwrap_or(0);
                                                party_busy.set(true);
                                                spawn(async move {
                                                    let mut ev = document::eval("let v = document.querySelector('.player-video'); dioxus.send(v ? [v.currentTime||0, v.paused ? 0 : 1, v.duration||0] : [0,1,0]);");
                                                    let (pos, playing, dur) = match ev.recv::<Vec<f64>>().await {
                                                        Ok(v) if v.len() >= 3 => (v[0], v[1] > 0.5, v[2]),
                                                        _ => (0.0, true, 0.0),
                                                    };
                                                    match api.create_party(&fn_p, &mode, pos, playing, dur, track, proj).await {
                                                        Ok(res) => {
                                                            party_join_rem.set(res.expires_in_sec);
                                                            party_viewers.set(0);
                                                            if proj {
                                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = true; v.style.opacity = '0.06'; }");
                                                            }
                                                            active_party.set(Some(res));
                                                        }
                                                        Err(e) => toast.error(e),
                                                    }
                                                    party_busy.set(false);
                                                });
                                            }
                                        },
                                        if party_busy() { "Starting Party…" } else { "Start Movie Party" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Windows 11-Style Share Modal
            if drawer() == Some("share") {
                {
                    let copy_url = url.clone();
                    let copy_link_url = url.clone();
                    let sys_url = url.clone();
                    let sys_name = filename.clone();
                    let mail_name = filename.clone();
                    let mail_url = url.clone();
                    let tab_url = url.clone();
                    let dl_url = url.clone();
                    let dl_name = filename.clone();
                    let is_local_share = is_local;
                    let thumb_url = url.clone();

                    rsx! {
                        div {
                            class: "player-drawer-backdrop",
                            onclick: move |_| drawer.set(None),
                            div {
                                class: "player-drawer-modal photo-share-modal",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "player-drawer-header",
                                    h4 {
                                        Icon { kind: IconKind::Share, size: 17 }
                                        span { "Share" }
                                    }
                                    button {
                                        class: "icon-button sm",
                                        title: "Close Share",
                                        onclick: move |_| drawer.set(None),
                                        Icon { kind: IconKind::Close, size: 16 }
                                    }
                                }

                                div { class: "player-drawer-body photo-share-body",
                                    // Shared File Summary Card
                                    div { class: "share-file-card",
                                        div { class: "share-file-thumb",
                                            img { src: "{thumb_url}", alt: "{filename}" }
                                        }
                                        div { class: "share-file-meta",
                                            div { class: "share-file-name", title: "{filename}", "{filename}" }
                                            div { class: "share-file-sub",
                                                span { "{size_badge_text}" }
                                                span { "•" }
                                                span { "{ext_badge_text}" }
                                                span { "•" }
                                                span { "{photo_dims}" }
                                            }
                                        }
                                        div { class: "share-file-actions",
                                            button {
                                                class: "share-mini-pill",
                                                title: "Open Adjust & Filters",
                                                onclick: move |_| {
                                                    photo_edit_open.set(true);
                                                    drawer.set(None);
                                                },
                                                Icon { kind: IconKind::Edit, size: 13 }
                                                span { "Edit" }
                                            }
                                            button {
                                                class: "share-mini-icon-btn",
                                                title: "Copy image bitmap or link",
                                                onclick: move |_| {
                                                    let u = copy_url.clone();
                                                    let mut fb = share_feedback;
                                                    spawn(async move {
                                                        let mut ev = document::eval(&format!(
                                                            "(async function() {{
                                                                try {{
                                                                    let targetUrl = ({is_local_share} || {u:?}.startsWith('blob:')) ? {u:?} : (window.location.origin + {u:?});
                                                                    let img = document.getElementById('fastmojo-photo-img');
                                                                    if (img && window.ClipboardItem && navigator.clipboard && navigator.clipboard.write) {{
                                                                        let c = document.createElement('canvas');
                                                                        c.width = img.naturalWidth || img.width;
                                                                        c.height = img.naturalHeight || img.height;
                                                                        let ctx = c.getContext('2d');
                                                                        ctx.drawImage(img, 0, 0);
                                                                        let blob = await new Promise(res => c.toBlob(res, 'image/png'));
                                                                        if (blob) {{
                                                                            await navigator.clipboard.write([new ClipboardItem({{ 'image/png': blob }})]);
                                                                            dioxus.send('Image copied to clipboard');
                                                                            return;
                                                                        }}
                                                                    }}
                                                                    await navigator.clipboard.writeText(targetUrl);
                                                                    dioxus.send('Link copied to clipboard');
                                                                }} catch (_) {{
                                                                    try {{
                                                                        await navigator.clipboard.writeText({u:?});
                                                                        dioxus.send('Link copied to clipboard');
                                                                    }} catch (__) {{
                                                                        dioxus.send('Clipboard unavailable');
                                                                    }}
                                                                }}
                                                            }})();"
                                                        ));
                                                        if let Ok(msg) = ev.recv::<String>().await {
                                                            fb.set(Some(msg));
                                                        }
                                                    });
                                                },
                                                Icon { kind: IconKind::Link, size: 15 }
                                            }
                                        }
                                    }

                                    if let Some(msg) = share_feedback.read().as_ref() {
                                        div { class: "share-feedback-pill", "{msg}" }
                                    }

                                    div { class: "share-section-divider" }
                                    div { class: "share-section-title", "Share using" }

                                    div { class: "share-apps-grid",
                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let su = sys_url.clone();
                                                let sn = sys_name.clone();
                                                let mut fb = share_feedback;
                                                spawn(async move {
                                                    let mut ev = document::eval(&format!(
                                                        "(async function() {{
                                                            let fullUrl = ({is_local_share} || {su:?}.startsWith('blob:')) ? {su:?} : (window.location.origin + {su:?});
                                                            if (navigator.share) {{
                                                                try {{
                                                                    await navigator.share({{ title: {sn:?}, text: {sn:?}, url: fullUrl }});
                                                                    dioxus.send('Opened system share dialog');
                                                                    return;
                                                                }} catch (err) {{
                                                                    if (err && err.name === 'AbortError') {{
                                                                        dioxus.send('Share cancelled');
                                                                        return;
                                                                    }}
                                                                }}
                                                            }}
                                                            if (navigator.clipboard) {{
                                                                await navigator.clipboard.writeText(fullUrl);
                                                                dioxus.send('System Share not supported here — copied link instead');
                                                            }} else {{
                                                                dioxus.send('System Share unavailable in this browser');
                                                            }}
                                                        }})();"
                                                    ));
                                                    if let Ok(msg) = ev.recv::<String>().await {
                                                        fb.set(Some(msg));
                                                    }
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-blue",
                                                Icon { kind: IconKind::Share, size: 20 }
                                            }
                                            span { class: "share-app-label", "Nearby Share" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let lu = copy_link_url.clone();
                                                let mut fb = share_feedback;
                                                spawn(async move {
                                                    let mut ev = document::eval(&format!(
                                                        "(async function() {{
                                                            let fullUrl = ({is_local_share} || {lu:?}.startsWith('blob:')) ? {lu:?} : (window.location.origin + {lu:?});
                                                            try {{
                                                                await navigator.clipboard.writeText(fullUrl);
                                                                dioxus.send('Link copied to clipboard');
                                                            }} catch (_) {{
                                                                dioxus.send('Copy failed');
                                                            }}
                                                        }})();"
                                                    ));
                                                    if let Ok(msg) = ev.recv::<String>().await {
                                                        fb.set(Some(msg));
                                                    }
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-slate",
                                                Icon { kind: IconKind::Link, size: 20 }
                                            }
                                            span { class: "share-app-label", "Copy Link" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let mut fb = share_feedback;
                                                spawn(async move {
                                                    let mut ev = document::eval(
                                                        "(async function() {
                                                            try {
                                                                let img = document.getElementById('fastmojo-photo-img');
                                                                if (!img) { dioxus.send('Image not loaded'); return; }
                                                                let c = document.createElement('canvas');
                                                                c.width = img.naturalWidth || img.width;
                                                                c.height = img.naturalHeight || img.height;
                                                                c.getContext('2d').drawImage(img, 0, 0);
                                                                let blob = await new Promise(res => c.toBlob(res, 'image/png'));
                                                                if (blob && window.ClipboardItem && navigator.clipboard && navigator.clipboard.write) {
                                                                    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
                                                                    dioxus.send('Copied image to clipboard');
                                                                } else {
                                                                    dioxus.send('Clipboard image write not supported');
                                                                }
                                                            } catch (_) {
                                                                dioxus.send('Failed to copy image');
                                                            }
                                                        })();"
                                                    );
                                                    if let Ok(msg) = ev.recv::<String>().await {
                                                        fb.set(Some(msg));
                                                    }
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-indigo",
                                                Icon { kind: IconKind::Image, size: 20 }
                                            }
                                            span { class: "share-app-label", "Copy Image" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let mn = mail_name.clone();
                                                let mu = mail_url.clone();
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "let fullUrl = ({is_local_share} || {mu:?}.startsWith('blob:')) ? {mu:?} : (window.location.origin + {mu:?});
                                                         window.location.href = 'mailto:?subject=' + encodeURIComponent('Shared: ' + {mn:?}) + '&body=' + encodeURIComponent(fullUrl);"
                                                    ));
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-sky",
                                                Icon { kind: IconKind::File, size: 20 }
                                            }
                                            span { class: "share-app-label", "Email" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let tu = tab_url.clone();
                                                spawn(async move {
                                                    let _ = document::eval(&format!("window.open({tu:?}, '_blank');"));
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-teal",
                                                Icon { kind: IconKind::ArrowUpRight, size: 20 }
                                            }
                                            span { class: "share-app-label", "New Tab" }
                                        }

                                        a {
                                            class: "share-app-tile",
                                            href: "{dl_url}",
                                            download: "{dl_name}",
                                            div { class: "share-app-icon share-accent-emerald",
                                                Icon { kind: IconKind::Download, size: 20 }
                                            }
                                            span { class: "share-app-label", "Download" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                on_close.call(());
                                                nav.push(Route::Convert {});
                                            },
                                            div { class: "share-app-icon share-accent-red",
                                                Icon { kind: IconKind::Convert, size: 20 }
                                            }
                                            span { class: "share-app-label", "File Studio" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Delete Confirmation inside Viewer
            if confirm_delete() {
                {
                    let del_name = filename.clone();
                    let del_name_btn = del_name.clone();
                    let is_local_del = is_local;
                    rsx! {
                        div {
                            class: "player-drawer-backdrop",
                            onclick: move |_| confirm_delete.set(false),
                            div {
                                class: "player-drawer-modal photo-delete-confirm",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "player-drawer-header",
                                    h4 {
                                        Icon { kind: IconKind::Trash, size: 17 }
                                        span { "Delete Image" }
                                    }
                                    button {
                                        class: "icon-button sm",
                                        onclick: move |_| confirm_delete.set(false),
                                        Icon { kind: IconKind::Close, size: 16 }
                                    }
                                }
                                div { class: "player-drawer-body",
                                    p { class: "photo-delete-msg",
                                        if is_local_del {
                                            "Remove "
                                        } else {
                                            "Permanently delete "
                                        }
                                        strong { "{del_name}" }
                                        if is_local_del {
                                            " from your local library?"
                                        } else {
                                            " from server storage?"
                                        }
                                    }
                                    div { class: "photo-delete-actions",
                                        button {
                                            class: "button secondary sm",
                                            onclick: move |_| confirm_delete.set(false),
                                            "Cancel"
                                        }
                                        button {
                                            class: "button danger sm",
                                            onclick: move |_| {
                                                confirm_delete.set(false);
                                                on_delete.call(del_name_btn.clone());
                                            },
                                            "Delete"
                                        }
                                    }
                                }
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
fn EqBandSlider(
    label: &'static str,
    min: f64,
    max: f64,
    band_idx: usize,
    mut val: Signal<f64>,
) -> Element {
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
