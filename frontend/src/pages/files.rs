//! File Manager explorer (Phase A + B): tabs, dual-pane split/compare, background job queue
//! drawer, batch rename, file shelf, per-folder view persistence and Quick Look.

use dioxus::html::HasFileData;
use dioxus::html::input_data::MouseButton;
use dioxus::html::FileData;
use dioxus::prelude::*;

use crate::api::types::{
    FsBatchRenameRequest, FsEntry, FsJob, FsRoot, FsShelfTransferResponse,
};
use crate::api::{use_api_client, ApiClient};
use crate::components::fs_jobs_drawer::FsJobsDrawer;
use crate::components::fs_pane::{
    activate_tab, close_tab, compute_compare, finish_resize, focus_address_input,
    focus_element_by_id, format_bytes, go_history_pane, go_up_pane, is_archive_filename, kind_icon,
    load_pane, navigate_pane, new_tab, parent_folder_of_file, parent_path, refresh_all_panes,
    refresh_pane, render_pane, select_all_pane, set_pane_view, toggle_pane_hidden, toggle_split,
    toggle_tab_pin, update_resize, BatchState, CompareMode, CompareResult, ExplorerState,
    ModalKind, Pane, Tab, UiState, ViewMode,
};
use crate::components::fs_quick_look::FsQuickLook;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::{use_toast, ToastState};
use crate::path_display::friendly_storage_path;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn active_indices(state: Signal<ExplorerState>) -> (usize, usize) {
    let st = state.read();
    let ti = st.active_tab;
    let pi = st.tabs.get(ti).map(|t| t.active_pane).unwrap_or(0);
    (ti, pi)
}

fn active_pane_selection(state: Signal<ExplorerState>) -> (Vec<String>, String) {
    let st = state.read();
    match st.active_pane() {
        Some(p) => (p.selected_paths(), p.path.clone()),
        None => (Vec::new(), String::new()),
    }
}

/// Creates a LAN transfer session and uploads browser/OS-dropped files into it.
async fn quick_share_upload_files(
    api: ApiClient,
    files: Vec<FileData>,
) -> Result<FsShelfTransferResponse, String> {
    if files.is_empty() {
        return Err("No files selected".to_string());
    }
    if files.len() > 25 {
        return Err("Quick Share supports up to 25 files at a time".to_string());
    }
    let mut payload = Vec::with_capacity(files.len());
    let mut names = Vec::with_capacity(files.len());
    for f in files {
        let name = f.name();
        let bytes = f
            .read_bytes()
            .await
            .map_err(|e| format!("Could not read {name}: {e}"))?;
        payload.push((name.clone(), bytes.to_vec()));
        names.push(name);
    }
    let sess = api.create_transfer(&[]).await?;
    if let Err(err) = api
        .upload_transfer_files(&sess.session_id, &sess.session_token, payload)
        .await
    {
        let _ = api.stop_transfer(&sess.session_id).await;
        return Err(err);
    }
    let files = api
        .list_transfer_files(&sess.session_id, &sess.session_token)
        .await
        .map(|r| r.files)
        .unwrap_or_default();
    Ok(FsShelfTransferResponse {
        session_id: sess.session_id,
        pin: sess.pin,
        session_token: sess.session_token,
        lan_ip: sess.lan_ip,
        expires_at: sess.expires_at,
        expires_in_sec: sess.expires_in_sec,
        join_url: sess.join_url,
        qr_svg: sess.qr_svg,
        files,
        staged: names,
    })
}

fn upsert_job(mut state: Signal<ExplorerState>, job: FsJob) {
    let mut st = state.write();
    if let Some(existing) = st.jobs.iter_mut().find(|j| j.id == job.id) {
        *existing = job;
    } else {
        st.jobs.insert(0, job);
        st.jobs.truncate(50);
    }
    st.jobs_active_count = st.jobs.iter().filter(|j| j.active).count();
}

#[allow(clippy::too_many_arguments)]
fn submit_job(
    state: Signal<ExplorerState>,
    api: ApiClient,
    mut toast: ToastState,
    kind: &'static str,
    sources: Vec<String>,
    dest: Option<String>,
    trash: bool,
    conflict_policy: &'static str,
    started_msg: String,
) {
    if sources.is_empty() {
        toast.info("Select one or more items first");
        return;
    }
    spawn(async move {
        match api
            .fs_job_submit(kind, &sources, dest.as_deref(), trash, conflict_policy)
            .await
        {
            Ok(job) => {
                upsert_job(state, job);
                if !started_msg.is_empty() {
                    toast.info(started_msg);
                }
            }
            Err(err) => toast.error(err),
        }
    });
}

fn run_batch_preview(mut ui: Signal<UiState>, api: ApiClient) {
    let (seq, req) = {
        let mut u = ui.write();
        let Some(b) = u.batch.as_mut() else {
            return;
        };
        b.preview_seq += 1;
        b.previewing = true;
        b.preview_error = None;
        b.error = None;
        (
            b.preview_seq,
            FsBatchRenameRequest {
                paths: b.paths.clone(),
                pattern: b.pattern.clone(),
                find: b.find.clone(),
                replace: b.replace.clone(),
                use_regex: b.use_regex,
                case: b.case.clone(),
                start: b.start,
                step: b.step,
                dry_run: true,
                date: if b.date.trim().is_empty() {
                    None
                } else {
                    Some(b.date.clone())
                },
            },
        )
    };
    spawn(async move {
        let _ = document::eval("new Promise(r => setTimeout(r, 220))").await;
        {
            let current = ui
                .peek()
                .batch
                .as_ref()
                .map(|b| b.preview_seq == seq)
                .unwrap_or(false);
            if !current {
                return;
            }
        }
        let res = api.fs_batch_rename(&req).await;
        let mut u = ui.write();
        if let Some(b) = u.batch.as_mut() {
            if b.preview_seq != seq {
                return;
            }
            b.previewing = false;
            match res {
                Ok(preview) => {
                    b.preview = Some(preview);
                    b.preview_error = None;
                }
                Err(err) => {
                    b.preview = None;
                    b.preview_error = Some(err);
                }
            }
        }
    });
}

fn root_item(root: &FsRoot, active: bool, navigate_to: Callback<String>) -> Element {
    let path = root.path.clone();
    let name = root.name.clone();
    let title = friendly_storage_path(&root.path);
    let icon = match root.kind.as_str() {
        "drive" => IconKind::Server,
        "workspace" => IconKind::Vault,
        "pinned" => IconKind::Link,
        "nas" => IconKind::Cloud,
        _ => IconKind::Folder,
    };
    let free_label = root
        .free_bytes
        .map(|f| format!("{} free", format_bytes(f)))
        .unwrap_or_default();
    rsx! {
        button {
            key: "{root.id}",
            class: if active { "fs-root-item active" } else { "fs-root-item" },
            r#type: "button",
            title: "{title}",
            onclick: move |_| navigate_to.call(path.clone()),
            Icon { kind: icon, size: 16 }
            span { class: "fs-root-name", "{name}" }
            if !free_label.is_empty() {
                span { class: "fs-root-meta", "{free_label}" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Explorer page
// ---------------------------------------------------------------------------

#[component]
pub fn Files() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let mut handoff = use_context::<crate::app::HandoffState>();
    let docs_cache = use_context::<crate::app::DocsCacheState>();

    let mut state = use_signal(ExplorerState::default);
    let mut ui = use_signal(UiState::default);
    let mut roots_nonce = use_signal(|| 0u32);
    let mut initialized = use_signal(|| false);
    let mut docs_view_open = use_signal(|| false);
    let mut docs_loading = use_signal(|| false);
    let mut docs_items = use_signal(move || docs_cache.cache.read().items.clone());
    let mut docs_error = use_signal(|| None::<String>);
    let mut docs_ext_filter = use_signal(|| "all".to_string());
    let mut docs_search_open = use_signal(|| false);
    let mut docs_search_q = use_signal(String::new);
    let mut docs_view_mode = use_signal(|| "list".to_string());
    let mut docs_sort_mode = use_signal(|| "date_desc".to_string());
    let mut docs_view_menu_open = use_signal(|| false);
    let mut docs_more_menu_open = use_signal(|| false);
    let mut docs_select_mode = use_signal(|| false);
    let mut docs_selected = use_signal(std::collections::HashSet::<String>::new);
    let mut docs_confirm_delete = use_signal(|| false);
    let nav_back_home = use_navigator();
    let mut mobile_tools_open = use_signal(|| false);
    let mut plus_menu_open = use_signal(|| false);
    let mut mobile_tools_cat = use_signal(|| "create".to_string());
    let mut address_bar_open = use_signal(|| false);
    let mut mobile_search_open = use_signal(|| false);
    let mut mobile_sel_more_open = use_signal(|| false);
    let mut ptr_start_y = use_signal(|| Option::<f64>::None);
    let mut quick_drag_over = use_signal(|| false);

    // ---- cross-page category handoff (global search across all sources: WhatsApp, Chrome, DCIM, etc.) ----
    let api_handoff_fs = api.clone();
    use_effect(move || {
        let q_opt = handoff.pending.read().fs_search_query.clone();
        if let Some(q) = q_opt {
            handoff.pending.write().fs_search_query = None;
            let trimmed = q.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            let api_c = api_handoff_fs.clone();
            if trimmed.eq_ignore_ascii_case("type:document") {
                docs_view_open.set(true);
                let cached_ready = docs_cache.cache.read().loaded;
                if cached_ready {
                    let cached_items = docs_cache.cache.read().items.clone();
                    docs_items.set(cached_items);
                    docs_loading.set(false);
                } else {
                    docs_loading.set(true);
                }
                docs_error.set(None);
                docs_ext_filter.set("all".to_string());
                docs_search_q.set(String::new());
                docs_search_open.set(false);
                let mut docs_cache_c = docs_cache;
                spawn(async move {
                    let (scan_root, conv_root) = match api_c.fs_roots().await {
                        Ok(r) => {
                            let primary = r
                                .roots
                                .iter()
                                .find(|rt| {
                                    rt.id == "drive:internal"
                                        || rt.path == "/storage/emulated/0"
                                        || rt.path == "/sdcard"
                                })
                                .or_else(|| {
                                    r.roots
                                        .iter()
                                        .find(|rt| rt.kind == "drive" && !rt.path.trim().is_empty())
                                })
                                .map(|rt| rt.path.clone())
                                .filter(|p| !p.trim().is_empty())
                                .or_else(|| (!r.home.trim().is_empty()).then_some(r.home.clone()))
                                .or_else(|| {
                                    (!r.default_path.trim().is_empty())
                                        .then_some(r.default_path.clone())
                                });
                            let conv = r
                                .roots
                                .iter()
                                .find(|rt| {
                                    rt.id == "workspace:converted" && !rt.path.trim().is_empty()
                                })
                                .map(|rt| rt.path.clone());
                            (primary, conv)
                        }
                        Err(_) => (None, None),
                    };
                    match api_c
                        .fs_search("type:document", scan_root.as_deref(), 3000, false)
                        .await
                    {
                        Ok(r) => {
                            let mut entries = r.entries;
                            entries.retain(|e| !e.is_dir);
                            let mut seen: std::collections::HashSet<String> =
                                entries.iter().map(|e| e.path.to_lowercase()).collect();
                            if let Ok(ppt_res) = api_c
                                .fs_search(
                                    "ext:ppt ext:pptx ext:odp ext:pps ext:ppsx ext:pptm",
                                    scan_root.as_deref(),
                                    500,
                                    false,
                                )
                                .await
                            {
                                for e in ppt_res.entries {
                                    if !e.is_dir && seen.insert(e.path.to_lowercase()) {
                                        entries.push(e);
                                    }
                                }
                            }
                            if let Some(cr) = conv_root.as_deref() {
                                if let Ok(cr_res) =
                                    api_c.fs_search("type:document", Some(cr), 300, false).await
                                {
                                    for e in cr_res.entries {
                                        if !e.is_dir && seen.insert(e.path.to_lowercase()) {
                                            entries.push(e);
                                        }
                                    }
                                }
                            }
                            entries.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
                            docs_items.set(entries.clone());
                            docs_cache_c.cache.set(crate::app::DocsCache {
                                items: entries,
                                loaded: true,
                            });
                            docs_error.set(None);
                        }
                        Err(err) => {
                            if !cached_ready {
                                docs_items.set(Vec::new());
                                docs_error.set(Some(err));
                            }
                        }
                    }
                    docs_loading.set(false);
                });
                return;
            }
            let (seq, hidden) = {
                let mut st = state.write();
                st.search_seq = st.search_seq.wrapping_add(1);
                st.search_query = trimmed.clone();
                st.search_loading = true;
                st.search_open = true;
                st.search_error = None;
                (st.search_seq, false)
            };
            spawn(async move {
                let res = api_c.fs_search(&trimmed, None, 200, hidden).await;
                let mut st = state.write();
                if st.search_seq != seq {
                    return;
                }
                st.search_loading = false;
                st.search_open = true;
                match res {
                    Ok(r) => {
                        st.search_source = r.source;
                        st.search_results = r.entries;
                        st.search_total = r.total;
                        st.search_truncated = r.truncated;
                        st.search_indexing = r.indexing;
                        st.search_error = None;
                    }
                    Err(err) => {
                        st.search_results.clear();
                        st.search_total = 0;
                        st.search_truncated = false;
                        st.search_indexing = false;
                        st.search_error = Some(err);
                    }
                }
            });
        }
    });

    // ---- roots loading / first-run tab ----
    let api_roots = api.clone();
    use_effect(move || {
        let _tick = roots_nonce();
        let api = api_roots.clone();
        spawn(async move {
            match api.fs_roots().await {
                Ok(res) => {
                    let start = if !res.default_path.trim().is_empty() {
                        res.default_path.clone()
                    } else {
                        res.home.clone()
                    };
                    let already = *initialized.peek();
                    {
                        let mut st = state.write();
                        st.roots = res.roots;
                        if st.home_path.trim().is_empty() {
                            st.home_path = res.home.clone();
                        }
                        if !already && !start.trim().is_empty() && st.tabs.is_empty() {
                            let tab_id = st.alloc_id();
                            let pane_id = st.alloc_id();
                            let pane = Pane::new(pane_id, &start);
                            st.tabs.push(Tab {
                                id: tab_id,
                                pinned: false,
                                panes: vec![pane],
                                active_pane: 0,
                                split: false,
                                sync_nav: false,
                                compare_mode: CompareMode::Off,
                            });
                            st.active_tab = 0;
                        }
                    }
                    if !already && !start.trim().is_empty() {
                        initialized.set(true);
                        load_pane(state, api.clone(), 0, 0, false);
                    }
                }
                Err(err) => {
                    if !*initialized.peek() {
                        let mut st = state.write();
                        if st.tabs.is_empty() {
                            let tab_id = st.alloc_id();
                            let pane_id = st.alloc_id();
                            let mut pane = Pane::new(pane_id, "");
                            pane.load_error = Some(err);
                            st.tabs.push(Tab {
                                id: tab_id,
                                pinned: false,
                                panes: vec![pane],
                                active_pane: 0,
                                split: false,
                                sync_nav: false,
                                compare_mode: CompareMode::Off,
                            });
                            st.active_tab = 0;
                        }
                    }
                }
            }
        });
    });

    // ---- initial shelf + jobs fetch ----
    let api_boot = api.clone();
    use_effect(move || {
        let _ = document::eval(
            r#"(function(){
                if (window.__fma_fs_lp_bound) return;
                window.__fma_fs_lp_bound = true;
                document.addEventListener('error', function(e){
                    if (e.target && e.target.classList && e.target.classList.contains('docs-thumb-img')) {
                        e.target.style.display = 'none';
                    }
                }, true);
                var timer = null, startX = 0, startY = 0, activeRow = null, fired = false, blockNextClick = false;
                var SEL = '.fs-row, .fs-list-row, .fs-tile, .docs-row, .docs-card';
                function clear(){ if (timer) { clearTimeout(timer); timer = null; } activeRow = null; }
                document.addEventListener('pointerdown', function(e){
                    if (e.pointerType !== 'touch' && e.pointerType !== 'pen') return;
                    var row = e.target && e.target.closest ? e.target.closest(SEL) : null;
                    if (!row) return;
                    clear();
                    fired = false;
                    activeRow = row;
                    startX = e.clientX;
                    startY = e.clientY;
                    timer = setTimeout(function(){
                        if (!activeRow) return;
                        fired = true;
                        blockNextClick = true;
                        try { if (navigator.vibrate) navigator.vibrate(18); } catch(_){}
                        if (activeRow.classList && (activeRow.classList.contains('docs-row') || activeRow.classList.contains('docs-card'))) {
                            activeRow.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
                        } else {
                            var ev = new MouseEvent('click', { bubbles: true, cancelable: true, ctrlKey: true });
                            ev.__fmaLpSynth = true;
                            activeRow.dispatchEvent(ev);
                        }
                    }, 420);
                }, { passive: true });
                document.addEventListener('pointermove', function(e){
                    if (!timer) return;
                    if (Math.abs(e.clientX - startX) > 10 || Math.abs(e.clientY - startY) > 10) clear();
                }, { passive: true });
                document.addEventListener('pointerup', function(){ clear(); }, { passive: true });
                document.addEventListener('pointercancel', function(){ clear(); fired = false; blockNextClick = false; }, { passive: true });
                document.addEventListener('click', function(e){
                    if (e.__fmaLpSynth) return;
                    if (blockNextClick) {
                        blockNextClick = false;
                        fired = false;
                        e.stopPropagation();
                        e.preventDefault();
                    }
                }, true);
                document.addEventListener('contextmenu', function(e){
                    var row = e.target && e.target.closest ? e.target.closest(SEL) : null;
                    if (row && (fired || timer)) e.preventDefault();
                });
            })();"#,
        );
        let api = api_boot.clone();
        spawn(async move {
            if let Ok(shelf) = api.fs_shelf_list().await {
                state.write().shelf = shelf.items;
            }
            if let Ok(jobs) = api.fs_jobs_list().await {
                let mut st = state.write();
                st.jobs = jobs.jobs;
                st.jobs_active_count = jobs.active_count;
            }
            if let Ok(status) = api.fs_index_status().await {
                state.write().index_status = Some(status);
            }
        });
    });

    // ---- background job polling ----
    let api_poll = api.clone();
    use_effect(move || {
        let api = api_poll.clone();
        spawn(async move {
            loop {
                let active_now = state.peek().jobs_active_count;
                let delay = if active_now > 0 { 350 } else { 1500 };
                let _ = document::eval(&format!("new Promise(r => setTimeout(r, {delay}))")).await;
                let (prev_active, prev_finished, had_jobs) = {
                    let st = state.peek();
                    let finished = st
                        .jobs
                        .iter()
                        .filter(|j| {
                            matches!(j.status.as_str(), "completed" | "cancelled" | "failed")
                        })
                        .count();
                    (st.jobs_active_count, finished, !st.jobs.is_empty())
                };
                let Ok(res) = api.fs_jobs_list().await else {
                    continue;
                };
                let now_active = res.active_count;
                let now_finished = res
                    .jobs
                    .iter()
                    .filter(|j| matches!(j.status.as_str(), "completed" | "cancelled" | "failed"))
                    .count();
                let needs_conflict = res
                    .jobs
                    .iter()
                    .any(|j| j.status == "awaiting_conflict" && j.pending_conflict.is_some());
                let changed = {
                    let st = state.peek();
                    st.jobs != res.jobs || st.jobs_active_count != now_active
                };
                if changed {
                    let mut st = state.write();
                    st.jobs = res.jobs;
                    st.jobs_active_count = now_active;
                }
                if needs_conflict && !state.peek().jobs_drawer_open {
                    state.write().jobs_drawer_open = true;
                }
                if had_jobs && prev_active > 0 && now_finished > prev_finished {
                    refresh_all_panes(state, api.clone());
                    if let Ok(j) = api.fs_journal().await {
                        state.write().journal = j;
                    }
                    if let Ok(shelf) = api.fs_shelf_list().await {
                        state.write().shelf = shelf.items;
                    }
                }
            }
        });
    });

    // ---- navigation callbacks ----
    let api_nav = api.clone();
    let navigate_active = Callback::new(move |path: String| {
        let (ti, pi) = active_indices(state);
        navigate_pane(state, api_nav.clone(), ti, pi, path, true);
    });

    let api_hist = api.clone();
    let go_history_cb = Callback::new(move |delta: i64| {
        let (ti, pi) = active_indices(state);
        go_history_pane(state, api_hist.clone(), ti, pi, delta);
    });

    let api_up = api.clone();
    let go_up_cb = Callback::new(move |_: ()| {
        let (ti, pi) = active_indices(state);
        go_up_pane(state, api_up.clone(), ti, pi);
    });

    let api_refresh = api.clone();
    let refresh_active = Callback::new(move |_: ()| {
        let (ti, pi) = active_indices(state);
        refresh_pane(state, api_refresh.clone(), ti, pi);
    });

    let api_hidden = api.clone();
    let toggle_hidden_cb = Callback::new(move |_: ()| {
        let (ti, pi) = active_indices(state);
        toggle_pane_hidden(state, api_hidden.clone(), ti, pi);
    });

    let select_all_cb = Callback::new(move |_: ()| {
        let (ti, pi) = active_indices(state);
        select_all_pane(state, ti, pi);
    });

    let focus_active_address = Callback::new(move |_: ()| {
        let pane_id = { state.read().active_pane().map(|p| p.id) };
        if let Some(id) = pane_id {
            focus_address_input(id);
        }
    });

    let api_pin = api.clone();
    let pin_folder = Callback::new(move |_: ()| {
        let api = api_pin.clone();
        spawn(async move {
            match api.pick_folder().await {
                Ok(picked)
                    if picked.success && !picked.cancelled && !picked.path.trim().is_empty() =>
                {
                    match api.add_local_media_root(picked.path.trim()).await {
                        Ok(_) => {
                            roots_nonce.set(roots_nonce().wrapping_add(1));
                            toast.success("Folder pinned to the sidebar");
                        }
                        Err(err) => toast.error(err),
                    }
                }
                Ok(picked) if !picked.cancelled => {
                    toast.info(
                        picked
                            .error
                            .unwrap_or_else(|| "Folder picker unavailable".to_string()),
                    );
                }
                Ok(_) => {}
                Err(err) => toast.error(err),
            }
        });
    });

    // ---- clipboard ----
    let copy_selected = Callback::new(move |cut: bool| {
        let (paths, _) = active_pane_selection(state);
        if paths.is_empty() {
            toast.info("Select one or more items first");
            return;
        }
        let count = paths.len();
        state.write().clipboard = Some((paths, cut));
        toast.info(if cut {
            format!("Cut {count} item{}", if count == 1 { "" } else { "s" })
        } else {
            format!("Copied {count} item{}", if count == 1 { "" } else { "s" })
        });
    });

    let api_paste = api.clone();
    let paste_into_active = Callback::new(move |_: ()| {
        let clip = state.read().clipboard.clone();
        let Some((paths, is_cut)) = clip else {
            toast.info("Clipboard is empty");
            return;
        };
        let (_, dest) = active_pane_selection(state);
        if dest.trim().is_empty() || paths.is_empty() {
            return;
        }
        let api = api_paste.clone();
        let count = paths.len();
        spawn(async move {
            let kind = if is_cut { "move" } else { "copy" };
            match api
                .fs_job_submit(kind, &paths, Some(&dest), true, "ask")
                .await
            {
                Ok(job) => {
                    upsert_job(state, job);
                    if is_cut {
                        state.write().clipboard = None;
                    }
                    toast.info(if is_cut {
                        format!("Moving {count} item(s) to {dest}…")
                    } else {
                        format!("Copying {count} item(s) to {dest}…")
                    });
                }
                Err(err) => toast.error(err),
            }
        });
    });

    // ---- delete / rename / new folder / batch rename ----
    let open_new_folder = Callback::new(move |_: ()| {
        let mut u = ui.write();
        u.modal_input.clear();
        u.modal_error = None;
        u.modal_busy = false;
        u.modal = Some(ModalKind::NewFolder);
    });

    let open_rename = Callback::new(move |_: ()| {
        let target = {
            let st = state.read();
            st.active_pane().and_then(|p| {
                p.entries
                    .iter()
                    .find(|e| p.selected.contains(&e.path))
                    .map(|e| (e.path.clone(), e.name.clone()))
            })
        };
        if let Some((path, current_name)) = target {
            let mut u = ui.write();
            u.modal_input = current_name.clone();
            u.modal_error = None;
            u.modal_busy = false;
            u.modal = Some(ModalKind::Rename { path, current_name });
        } else {
            toast.info("Select an item to rename");
        }
    });

    let api_delete = api.clone();
    let delete_selected = Callback::new(move |permanent: bool| {
        let (paths, _) = active_pane_selection(state);
        if paths.is_empty() {
            return;
        }
        if permanent {
            let mut u = ui.write();
            u.modal_error = None;
            u.modal_busy = false;
            u.modal = Some(ModalKind::Delete {
                paths,
                permanent: true,
            });
            return;
        }
        let count = paths.len();
        submit_job(
            state,
            api_delete.clone(),
            toast,
            "delete",
            paths,
            None,
            true,
            "ask",
            format!(
                "Moving {count} item{} to the Recycle Bin…",
                if count == 1 { "" } else { "s" }
            ),
        );
    });

    let api_batch = api.clone();
    let open_batch_rename = Callback::new(move |_: ()| {
        let (paths, _) = active_pane_selection(state);
        if paths.is_empty() {
            toast.info("Select one or more items to batch rename");
            return;
        }
        {
            let mut u = ui.write();
            u.batch = Some(BatchState::new(paths));
            u.modal = None;
        }
        run_batch_preview(ui, api_batch.clone());
    });

    let api_modal = api.clone();
    let submit_modal = Callback::new(move |_: ()| {
        if ui.peek().modal_busy {
            return;
        }
        let Some(kind) = ui.peek().modal.clone() else {
            return;
        };
        let value = ui.peek().modal_input.trim().to_string();
        match kind {
            ModalKind::NewFolder => {
                if value.is_empty() {
                    ui.write().modal_error = Some("Enter a folder name".to_string());
                    return;
                }
                let (ti, pi) = active_indices(state);
                let parent = {
                    state
                        .read()
                        .active_pane()
                        .map(|p| p.path.clone())
                        .unwrap_or_default()
                };
                if parent.trim().is_empty() {
                    return;
                }
                {
                    let mut u = ui.write();
                    u.modal_busy = true;
                    u.modal_error = None;
                }
                let api = api_modal.clone();
                spawn(async move {
                    match api.fs_mkdir(&parent, &value).await {
                        Ok(res) => {
                            state.write().journal = res.journal.clone();
                            {
                                let mut u = ui.write();
                                u.modal = None;
                                u.modal_busy = false;
                            }
                            toast.success(format!("Created folder “{value}”"));
                            refresh_pane(state, api, ti, pi);
                        }
                        Err(err) => {
                            let mut u = ui.write();
                            u.modal_error = Some(err);
                            u.modal_busy = false;
                        }
                    }
                });
            }
            ModalKind::Rename { path, current_name } => {
                if value.is_empty() {
                    ui.write().modal_error = Some("Enter a new name".to_string());
                    return;
                }
                if value == current_name {
                    ui.write().modal = None;
                    return;
                }
                let (ti, pi) = active_indices(state);
                {
                    let mut u = ui.write();
                    u.modal_busy = true;
                    u.modal_error = None;
                }
                let api = api_modal.clone();
                spawn(async move {
                    match api.fs_rename(&path, &value).await {
                        Ok(res) => {
                            state.write().journal = res.journal.clone();
                            {
                                let mut u = ui.write();
                                u.modal = None;
                                u.modal_busy = false;
                            }
                            toast.success(format!("Renamed to “{value}”"));
                            refresh_pane(state, api, ti, pi);
                        }
                        Err(err) => {
                            let mut u = ui.write();
                            u.modal_error = Some(err);
                            u.modal_busy = false;
                        }
                    }
                });
            }
            ModalKind::Delete { paths, permanent } => {
                let count = paths.len();
                {
                    let mut u = ui.write();
                    u.modal_busy = true;
                    u.modal_error = None;
                }
                let api = api_modal.clone();
                spawn(async move {
                    match api
                        .fs_job_submit("delete", &paths, None, !permanent, "ask")
                        .await
                    {
                        Ok(job) => {
                            upsert_job(state, job);
                            {
                                let mut u = ui.write();
                                u.modal = None;
                                u.modal_busy = false;
                            }
                            toast.info(if permanent {
                                format!(
                                    "Deleting {count} item{} permanently…",
                                    if count == 1 { "" } else { "s" }
                                )
                            } else {
                                format!(
                                    "Moving {count} item{} to the Recycle Bin…",
                                    if count == 1 { "" } else { "s" }
                                )
                            });
                        }
                        Err(err) => {
                            let mut u = ui.write();
                            u.modal_error = Some(err);
                            u.modal_busy = false;
                        }
                    }
                });
            }
        }
    });

    // ---- batch rename preview / apply callbacks ----
    let api_bp = api.clone();
    let preview_now = Callback::new(move |_: ()| {
        run_batch_preview(ui, api_bp.clone());
    });

    let append_template = Callback::new(move |token: &'static str| {
        {
            let mut u = ui.write();
            if let Some(b) = u.batch.as_mut() {
                b.pattern.push_str(token);
            }
        }
        preview_now.call(());
    });

    let api_batch_apply = api.clone();
    let apply_batch = Callback::new(move |_: ()| {
        let req = {
            let mut u = ui.write();
            let Some(b) = u.batch.as_mut() else {
                return;
            };
            if b.busy {
                return;
            }
            let can_apply = b.preview.as_ref().map(|p| p.can_apply).unwrap_or(false);
            if !can_apply {
                if b.preview_error.is_none() && b.preview.is_some() {
                    b.error = Some("Fix rename errors before applying".to_string());
                }
                return;
            }
            b.busy = true;
            b.error = None;
            FsBatchRenameRequest {
                paths: b.paths.clone(),
                pattern: b.pattern.clone(),
                find: b.find.clone(),
                replace: b.replace.clone(),
                use_regex: b.use_regex,
                case: b.case.clone(),
                start: b.start,
                step: b.step,
                dry_run: false,
                date: if b.date.trim().is_empty() {
                    None
                } else {
                    Some(b.date.clone())
                },
            }
        };
        let api = api_batch_apply.clone();
        spawn(async move {
            let res = api.fs_batch_rename(&req).await;
            match res {
                Ok(done) => {
                    {
                        let mut st = state.write();
                        st.journal = done.journal.clone();
                        if let Some(p) = st.active_pane_mut() {
                            p.selected.clear();
                        }
                    }
                    ui.write().batch = None;
                    toast.success(format!("Renamed {} item(s)", done.renamed.unwrap_or(0)));
                    refresh_all_panes(state, api);
                }
                Err(err) => {
                    let mut u = ui.write();
                    if let Some(b) = u.batch.as_mut() {
                        b.busy = false;
                        b.error = Some(err);
                    }
                }
            }
        });
    });

    // ---- undo / redo ----
    let api_undo = api.clone();
    let do_undo = Callback::new(move |_: ()| {
        if !state.peek().journal.can_undo {
            return;
        }
        let api = api_undo.clone();
        spawn(async move {
            match api.fs_undo().await {
                Ok(res) => {
                    {
                        let mut st = state.write();
                        st.journal = res.journal.clone();
                        if let Some(p) = st.active_pane_mut() {
                            p.selected.clear();
                        }
                    }
                    toast.success(format!(
                        "Undid: {}",
                        res.label.unwrap_or_else(|| "operation".to_string())
                    ));
                    refresh_all_panes(state, api);
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_redo = api.clone();
    let do_redo = Callback::new(move |_: ()| {
        if !state.peek().journal.can_redo {
            return;
        }
        let api = api_redo.clone();
        spawn(async move {
            match api.fs_redo().await {
                Ok(res) => {
                    {
                        let mut st = state.write();
                        st.journal = res.journal.clone();
                        if let Some(p) = st.active_pane_mut() {
                            p.selected.clear();
                        }
                    }
                    toast.success(format!(
                        "Redid: {}",
                        res.label.unwrap_or_else(|| "operation".to_string())
                    ));
                    refresh_all_panes(state, api);
                }
                Err(err) => toast.error(err),
            }
        });
    });

    // ---- quick look ----
    let toggle_quick_look = Callback::new(move |_: ()| {
        if state.peek().quick_look.is_some() {
            state.write().quick_look = None;
            return;
        }
        let target = {
            let st = state.read();
            st.active_pane().and_then(|p| {
                p.entries
                    .iter()
                    .find(|e| p.selected.contains(&e.path))
                    .cloned()
            })
        };
        if let Some(entry) = target {
            state.write().quick_look = Some(entry);
        }
    });

    let api_open_selected = api.clone();
    let open_selected = Callback::new(move |_: ()| {
        let target = {
            let st = state.read();
            let Some(tab) = st.tabs.get(st.active_tab) else {
                return;
            };
            let pi = tab.active_pane;
            let Some(p) = tab.panes.get(pi) else {
                return;
            };
            p.entries
                .iter()
                .find(|e| p.selected.contains(&e.path))
                .cloned()
                .map(|e| (st.active_tab, pi, e))
        };
        if let Some((ti, pi, entry)) = target {
            if entry.is_dir {
                navigate_pane(state, api_open_selected.clone(), ti, pi, entry.path, true);
            } else if !entry.path.contains("::") && is_archive_filename(&entry.name) {
                let target = format!("{}::", entry.path);
                navigate_pane(state, api_open_selected.clone(), ti, pi, target, true);
            } else {
                state.write().quick_look = Some(entry);
            }
        }
    });

    // ---- Phase C: structured search + optional local index ----
    let api_search = api.clone();
    let run_search = Callback::new(move |_: ()| {
        let api = api_search.clone();
        let (query, root, hidden, seq) = {
            let mut st = state.write();
            let q = st.search_query.trim().to_string();
            st.search_seq += 1;
            let seq = st.search_seq;
            st.search_loading = false;
            if q.is_empty() {
                st.search_results.clear();
                st.search_total = 0;
                st.search_truncated = false;
                st.search_indexing = false;
                st.search_source.clear();
                st.search_error = None;
                st.search_open = false;
                return;
            }
            let active = st.active_pane().map(|p| p.path.clone()).unwrap_or_default();
            let hidden = st.active_pane().map(|p| p.show_hidden).unwrap_or(false);
            st.search_loading = true;
            st.search_open = true;
            st.search_error = None;
            (
                q,
                if active.trim().is_empty() {
                    None
                } else {
                    Some(active)
                },
                hidden,
                seq,
            )
        };
        spawn(async move {
            let _ = document::eval("new Promise(r => setTimeout(r, 260))").await;
            if state.peek().search_seq != seq {
                return;
            }
            let res = api.fs_search(&query, root.as_deref(), 200, hidden).await;
            let mut st = state.write();
            if st.search_seq != seq {
                return;
            }
            st.search_loading = false;
            st.search_open = true;
            match res {
                Ok(r) => {
                    st.search_source = r.source;
                    st.search_results = r.entries;
                    st.search_total = r.total;
                    st.search_truncated = r.truncated;
                    st.search_indexing = r.indexing;
                    st.search_error = None;
                }
                Err(err) => {
                    st.search_results.clear();
                    st.search_total = 0;
                    st.search_truncated = false;
                    st.search_indexing = false;
                    st.search_error = Some(err);
                }
            }
        });
    });

    let search_changed = Callback::new(move |value: String| {
        state.write().search_query = value;
        run_search.call(());
    });

    let append_filter = Callback::new(move |token: &'static str| {
        {
            let mut st = state.write();
            let trimmed = st.search_query.trim_end().to_string();
            if trimmed.is_empty() {
                st.search_query = format!("{token} ");
            } else if !trimmed.split_whitespace().any(|t| t == token) {
                st.search_query = format!("{trimmed} {token} ");
            }
        }
        run_search.call(());
    });

    let clear_search = Callback::new(move |_: ()| {
        let mut st = state.write();
        st.search_query.clear();
        st.search_results.clear();
        st.search_total = 0;
        st.search_truncated = false;
        st.search_indexing = false;
        st.search_loading = false;
        st.search_source.clear();
        st.search_error = None;
        st.search_open = false;
        st.search_seq += 1;
    });

    let api_result = api.clone();
    let open_search_result = Callback::new(move |entry: FsEntry| {
        let (ti, pi) = active_indices(state);
        let target = if entry.is_dir {
            entry.path.clone()
        } else if entry.path.contains("::") {
            parent_path(&entry.path).unwrap_or_else(|| entry.path.clone())
        } else {
            parent_folder_of_file(&entry.path).unwrap_or_else(|| entry.path.clone())
        };
        state.write().search_open = false;
        navigate_pane(state, api_result.clone(), ti, pi, target, true);
    });

    let api_index_enable = api.clone();
    let enable_index = Callback::new(move |_: ()| {
        if state.peek().index_busy {
            return;
        }
        let api = api_index_enable.clone();
        let roots: Vec<String> = {
            let st = state.peek();
            let p = st.active_pane().map(|p| p.path.clone()).unwrap_or_default();
            let existing = st
                .index_status
                .as_ref()
                .map(|s| s.roots.clone())
                .unwrap_or_default();
            if !p.trim().is_empty()
                && !p.contains("::")
                && !p.to_ascii_lowercase().starts_with("nas://")
            {
                vec![p]
            } else if !existing.is_empty() {
                existing
            } else if !st.home_path.trim().is_empty() {
                vec![st.home_path.clone()]
            } else {
                Vec::new()
            }
        };
        if roots.is_empty() {
            toast.info("Open a local folder to index");
            return;
        }
        {
            let mut st = state.write();
            st.index_busy = true;
            st.index_error = None;
        }
        spawn(async move {
            match api.fs_index_config(Some(true), Some(&roots), None).await {
                Ok(mut res) => {
                    state.write().index_status = Some(res.clone());
                    for _ in 0..120 {
                        if !res.building {
                            break;
                        }
                        let _ = document::eval("new Promise(r => setTimeout(r, 350))").await;
                        match api.fs_index_status().await {
                            Ok(next) => {
                                res = next;
                                state.write().index_status = Some(res.clone());
                            }
                            Err(_) => break,
                        }
                    }
                    {
                        let mut st = state.write();
                        st.index_busy = false;
                        if let Some(err) = res.error.clone() {
                            st.index_error = Some(err);
                        }
                    }
                    if res.entry_count > 0 {
                        toast.success(format!("Index ready: {} entries", res.entry_count));
                    }
                    run_search.call(());
                }
                Err(err) => {
                    state.write().index_busy = false;
                    state.write().index_error = Some(err.clone());
                    toast.error(err);
                }
            }
        });
    });

    let api_index_rebuild = api.clone();
    let rebuild_index = Callback::new(move |_: ()| {
        if state.peek().index_busy {
            return;
        }
        let api = api_index_rebuild.clone();
        {
            let mut st = state.write();
            st.index_busy = true;
            st.index_error = None;
        }
        spawn(async move {
            match api.fs_index_rebuild().await {
                Ok(mut res) => {
                    state.write().index_status = Some(res.clone());
                    for _ in 0..120 {
                        if !res.building {
                            break;
                        }
                        let _ = document::eval("new Promise(r => setTimeout(r, 350))").await;
                        match api.fs_index_status().await {
                            Ok(next) => {
                                res = next;
                                state.write().index_status = Some(res.clone());
                            }
                            Err(_) => break,
                        }
                    }
                    {
                        let mut st = state.write();
                        st.index_busy = false;
                        if let Some(err) = res.error.clone() {
                            st.index_error = Some(err);
                        }
                    }
                    toast.success(format!("Index rebuilt: {} entries", res.entry_count));
                    run_search.call(());
                }
                Err(err) => {
                    state.write().index_busy = false;
                    state.write().index_error = Some(err.clone());
                    toast.error(err);
                }
            }
        });
    });

    let api_index_disable = api.clone();
    let disable_index = Callback::new(move |_: ()| {
        if state.peek().index_busy {
            return;
        }
        let api = api_index_disable.clone();
        state.write().index_busy = true;
        spawn(async move {
            match api.fs_index_config(Some(false), None, None).await {
                Ok(status) => {
                    let mut st = state.write();
                    st.index_busy = false;
                    st.index_status = Some(status);
                }
                Err(err) => {
                    state.write().index_busy = false;
                    state.write().index_error = Some(err.clone());
                    toast.error(err);
                }
            }
            run_search.call(());
        });
    });

    // ---- Phase C: safe archive extraction (selected entries, or all when none selected) ----
    let api_extract = api.clone();
    let extract_archive_cb = Callback::new(move |_: ()| {
        let api = api_extract.clone();
        let (path, entries) = {
            let st = state.peek();
            let Some(pane) = st.active_pane() else {
                return;
            };
            if !pane.path.contains("::") {
                return;
            }
            let entries = if pane.selected.is_empty() {
                None
            } else {
                Some(pane.selected.iter().cloned().collect::<Vec<_>>())
            };
            (pane.path.clone(), entries)
        };
        spawn(async move {
            match api.pick_folder().await {
                Ok(picked)
                    if picked.success && !picked.cancelled && !picked.path.trim().is_empty() =>
                {
                    match api
                        .fs_archive_extract(&path, picked.path.trim(), entries.as_deref())
                        .await
                    {
                        Ok(res) => toast.success(format!(
                            "Extracted {} item{} to {}",
                            res.count,
                            if res.count == 1 { "" } else { "s" },
                            res.dest
                        )),
                        Err(err) => toast.error(err),
                    }
                }
                Ok(picked) if !picked.cancelled => toast.info(
                    picked
                        .error
                        .unwrap_or_else(|| "Folder picker unavailable".to_string()),
                ),
                Ok(_) => {}
                Err(err) => toast.error(err),
            }
        });
    });

    // ---- shelf callbacks ----
    let api_shelf_add = api.clone();
    let add_to_shelf = Callback::new(move |_: ()| {
        let (paths, dest) = active_pane_selection(state);
        if paths.is_empty() {
            toast.info("Select one or more items to add to the shelf");
            return;
        }
        let count = paths.len();
        let api = api_shelf_add.clone();
        spawn(async move {
            match api.fs_shelf_add(&paths).await {
                Ok(res) => {
                    {
                        let mut st = state.write();
                        st.shelf = res.items;
                        st.shelf_open = true;
                    }
                    if !dest.trim().is_empty() {
                        let mut u = ui.write();
                        if u.shelf_dest.trim().is_empty() {
                            u.shelf_dest = dest;
                        }
                    }
                    toast.success(format!(
                        "Added {count} item{} to the shelf",
                        if count == 1 { "" } else { "s" }
                    ));
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_shelf_remove = api.clone();
    let shelf_remove_one = Callback::new(move |path: String| {
        let api = api_shelf_remove.clone();
        spawn(async move {
            match api.fs_shelf_remove(&[path]).await {
                Ok(res) => {
                    state.write().shelf = res.items;
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_shelf_clear = api.clone();
    let shelf_clear = Callback::new(move |_: ()| {
        let api = api_shelf_clear.clone();
        spawn(async move {
            match api.fs_shelf_clear().await {
                Ok(res) => {
                    state.write().shelf = res.items;
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_shelf_job = api.clone();
    let shelf_copy_move = Callback::new(move |is_move: bool| {
        let shelf_paths: Vec<String> = state.peek().shelf.iter().map(|s| s.path.clone()).collect();
        if shelf_paths.is_empty() {
            toast.info("The shelf is empty");
            return;
        }
        let dest = ui.peek().shelf_dest.trim().to_string();
        if dest.is_empty() {
            toast.info("Enter a destination folder (or click “Use active folder”)");
            return;
        }
        let count = shelf_paths.len();
        let api = api_shelf_job.clone();
        spawn(async move {
            let res = if is_move {
                api.fs_shelf_move(&dest, "ask").await
            } else {
                api.fs_shelf_copy(&dest, "ask").await
            };
            match res {
                Ok(job) => {
                    upsert_job(state, job);
                    toast.info(if is_move {
                        format!("Moving {count} shelf item(s) to {dest}…")
                    } else {
                        format!("Copying {count} shelf item(s) to {dest}…")
                    });
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_shelf_zip = api.clone();
    let shelf_zip = Callback::new(move |_: ()| {
        if state.peek().shelf.is_empty() {
            toast.info("The shelf is empty");
            return;
        }
        let dest = ui.peek().shelf_dest.trim().to_string();
        if dest.is_empty() {
            toast.info("Enter a destination folder for the ZIP archive");
            return;
        }
        let name = ui.peek().shelf_zip_name.trim().to_string();
        if ui.peek().shelf_busy {
            return;
        }
        ui.write().shelf_busy = true;
        let api = api_shelf_zip.clone();
        spawn(async move {
            let res = api.fs_shelf_zip(&dest, &name).await;
            ui.write().shelf_busy = false;
            match res {
                Ok(zip) => {
                    state.write().journal = zip.journal.clone();
                    toast.success(format!(
                        "Created {} ({} entries, {})",
                        zip.name,
                        zip.entries,
                        format_bytes(zip.size)
                    ));
                    refresh_all_panes(state, api);
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_shelf_convert = api.clone();
    let shelf_convert = Callback::new(move |_: ()| {
        if state.peek().shelf.is_empty() {
            toast.info("The shelf is empty");
            return;
        }
        if ui.peek().shelf_busy {
            return;
        }
        let fmt = ui.peek().shelf_convert_format.trim().to_string();
        let target = if fmt.is_empty() || fmt == "auto" {
            None
        } else {
            Some(fmt)
        };
        ui.write().shelf_busy = true;
        let api = api_shelf_convert.clone();
        spawn(async move {
            let res = api.fs_shelf_convert(target.as_deref()).await;
            ui.write().shelf_busy = false;
            match res {
                Ok(conv) => {
                    let converted = conv.converted;
                    let failed = conv.failed;
                    ui.write().shelf_convert_results = conv.results;
                    if failed == 0 {
                        toast.success(format!("Converted {converted} shelf file(s)"));
                    } else if converted > 0 {
                        toast.info(format!("Converted {converted} file(s), {failed} failed"));
                    } else {
                        toast.error(format!("Conversion failed for {failed} file(s)"));
                    }
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_shelf_transfer = api.clone();
    let shelf_transfer = Callback::new(move |_: ()| {
        if state.peek().shelf.is_empty() {
            toast.info("The shelf is empty");
            return;
        }
        if ui.peek().transfer_busy {
            return;
        }
        ui.write().transfer_busy = true;
        let api = api_shelf_transfer.clone();
        spawn(async move {
            let res = api.fs_shelf_transfer().await;
            let mut u = ui.write();
            u.transfer_busy = false;
            match res {
                Ok(sess) => {
                    u.transfer = Some(sess);
                }
                Err(err) => {
                    drop(u);
                    toast.error(err);
                }
            }
        });
    });

    let api_quick_share = api.clone();
    let quick_share_selected = Callback::new(move |_: ()| {
        let (paths, _) = active_pane_selection(state);
        if paths.is_empty() {
            toast.info("Select one or more files to Quick Share");
            return;
        }
        if paths.len() > 25 {
            toast.error("Quick Share supports up to 25 files at a time");
            return;
        }
        if ui.peek().transfer_busy {
            return;
        }
        ui.write().transfer_busy = true;
        let api = api_quick_share.clone();
        let mut toast = toast;
        spawn(async move {
            let res = api.fs_quick_share(&paths).await;
            let mut u = ui.write();
            u.transfer_busy = false;
            match res {
                Ok(sess) => {
                    let count = sess.staged.len();
                    u.transfer = Some(sess);
                    drop(u);
                    toast.success(format!(
                        "Quick Share ready for {count} file{}",
                        if count == 1 { "" } else { "s" }
                    ));
                }
                Err(err) => {
                    drop(u);
                    toast.error(err);
                }
            }
        });
    });

    let api_quick_files = api.clone();
    let quick_share_files = Callback::new(move |files: Vec<FileData>| {
        if files.is_empty() || ui.peek().transfer_busy {
            return;
        }
        if files.len() > 25 {
            toast.error("Quick Share supports up to 25 files at a time");
            return;
        }
        ui.write().transfer_busy = true;
        let api = api_quick_files.clone();
        let mut toast = toast;
        spawn(async move {
            let res = quick_share_upload_files(api, files).await;
            let mut u = ui.write();
            u.transfer_busy = false;
            match res {
                Ok(sess) => {
                    let count = sess.staged.len();
                    u.transfer = Some(sess);
                    drop(u);
                    toast.success(format!(
                        "Quick Share ready for {count} file{}",
                        if count == 1 { "" } else { "s" }
                    ));
                }
                Err(err) => {
                    drop(u);
                    toast.error(err);
                }
            }
        });
    });

    let api_stop_transfer = api.clone();
    let stop_transfer = Callback::new(move |_: ()| {
        let Some(sess) = ui.peek().transfer.clone() else {
            return;
        };
        let api = api_stop_transfer.clone();
        ui.write().transfer_busy = true;
        spawn(async move {
            let res = api.stop_transfer(&sess.session_id).await;
            {
                let mut u = ui.write();
                u.transfer_busy = false;
                u.transfer = None;
            }
            match res {
                Ok(()) => toast.success("Wi-Fi transfer session stopped"),
                Err(err) => toast.error(err),
            }
        });
    });

    let use_active_dest = Callback::new(move |_: ()| {
        let (_, path) = active_pane_selection(state);
        if !path.trim().is_empty() {
            ui.write().shelf_dest = path;
        }
    });

    let toggle_shelf = Callback::new(move |_: ()| {
        let open = !state.peek().shelf_open;
        state.write().shelf_open = open;
        if open && ui.peek().shelf_dest.trim().is_empty() {
            let (_, path) = active_pane_selection(state);
            if !path.trim().is_empty() {
                ui.write().shelf_dest = path;
            }
        }
    });

    // ---- jobs drawer callbacks ----
    let toggle_jobs = Callback::new(move |_: ()| {
        let open = !state.peek().jobs_drawer_open;
        state.write().jobs_drawer_open = open;
    });

    let api_job_pause = api.clone();
    let job_pause = Callback::new(move |job_id: String| {
        let api = api_job_pause.clone();
        spawn(async move {
            match api.fs_job_pause(&job_id).await {
                Ok(job) => upsert_job(state, job),
                Err(err) => toast.error(err),
            }
        });
    });

    let api_job_resume = api.clone();
    let job_resume = Callback::new(move |job_id: String| {
        let api = api_job_resume.clone();
        spawn(async move {
            match api.fs_job_resume(&job_id).await {
                Ok(job) => upsert_job(state, job),
                Err(err) => toast.error(err),
            }
        });
    });

    let api_job_cancel = api.clone();
    let job_cancel = Callback::new(move |job_id: String| {
        let api = api_job_cancel.clone();
        spawn(async move {
            match api.fs_job_cancel(&job_id).await {
                Ok(job) => {
                    upsert_job(state, job);
                    toast.info("Job cancelled");
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let api_job_resolve = api.clone();
    let job_resolve = Callback::new(move |(job_id, action, apply_all): (String, String, bool)| {
        let api = api_job_resolve.clone();
        spawn(async move {
            match api.fs_job_resolve(&job_id, &action, apply_all).await {
                Ok(job) => upsert_job(state, job),
                Err(err) => toast.error(err),
            }
        });
    });

    // ---- split view callbacks ----
    let api_split = api.clone();
    let toggle_split_cb = Callback::new(move |_: ()| {
        toggle_split(state, api_split.clone());
    });

    let toggle_sync_nav = Callback::new(move |_: ()| {
        let mut st = state.write();
        let idx = st.active_tab;
        if let Some(tab) = st.tabs.get_mut(idx) {
            tab.sync_nav = !tab.sync_nav;
        }
    });

    let set_compare = Callback::new(move |mode: CompareMode| {
        let mut st = state.write();
        let idx = st.active_tab;
        if let Some(tab) = st.tabs.get_mut(idx) {
            tab.compare_mode = mode;
        }
    });

    let api_other = api.clone();
    let copy_move_to_other = Callback::new(move |is_move: bool| {
        let info = {
            let st = state.read();
            let Some(tab) = st.tabs.get(st.active_tab) else {
                return;
            };
            if !tab.split || tab.panes.len() != 2 {
                return;
            }
            let active = tab.active_pane.min(1);
            let other = if active == 0 { 1 } else { 0 };
            (
                active,
                tab.panes[other].path.clone(),
                tab.panes[active].selected_paths(),
            )
        };
        let (active, dest, paths) = info;
        if paths.is_empty() {
            toast.info("Select one or more items in the active pane first");
            return;
        }
        if dest.trim().is_empty() {
            return;
        }
        let count = paths.len();
        if is_move {
            let mut st = state.write();
            let idx = st.active_tab;
            if let Some(tab) = st.tabs.get_mut(idx) {
                if let Some(p) = tab.panes.get_mut(active) {
                    p.selected.clear();
                }
            }
        }
        let api = api_other.clone();
        spawn(async move {
            let kind = if is_move { "move" } else { "copy" };
            match api
                .fs_job_submit(kind, &paths, Some(&dest), true, "ask")
                .await
            {
                Ok(job) => {
                    upsert_job(state, job);
                    toast.info(if is_move {
                        format!("Moving {count} item(s) to the other pane…")
                    } else {
                        format!("Copying {count} item(s) to the other pane…")
                    });
                }
                Err(err) => toast.error(err),
            }
        });
    });

    let activate_pane = Callback::new(move |pane_idx: usize| {
        let mut st = state.write();
        let idx = st.active_tab;
        if let Some(tab) = st.tabs.get_mut(idx) {
            if pane_idx < tab.panes.len() && tab.active_pane != pane_idx {
                tab.active_pane = pane_idx;
            }
        }
    });

    let modal_keydown = move |e: KeyboardEvent| match e.key() {
        Key::Enter => {
            e.prevent_default();
            e.stop_propagation();
            submit_modal.call(());
        }
        Key::Escape => {
            e.stop_propagation();
            if !ui.peek().modal_busy {
                ui.write().modal = None;
            }
        }
        _ => e.stop_propagation(),
    };

    // ---- render snapshots ----
    let ui_now = ui();
    let (
        tabs_snapshot,
        active_tab_idx,
        roots_snapshot,
        journal_now,
        shelf_now,
        shelf_open_now,
        jobs_now,
        jobs_active_now,
        jobs_drawer_open_now,
        clipboard_now,
        quick_look_now,
        search_query_now,
        search_results_now,
        search_source_now,
        search_total_now,
        search_truncated_now,
        search_indexing_now,
        search_loading_now,
        search_error_now,
        search_open_now,
        index_status_now,
        index_busy_now,
        index_error_now,
    ) = {
        let st = state.read();
        (
            st.tabs.clone(),
            st.active_tab,
            st.roots.clone(),
            st.journal.clone(),
            st.shelf.clone(),
            st.shelf_open,
            st.jobs.clone(),
            st.jobs_active_count,
            st.jobs_drawer_open,
            st.clipboard.clone(),
            st.quick_look.clone(),
            st.search_query.clone(),
            st.search_results.clone(),
            st.search_source.clone(),
            st.search_total,
            st.search_truncated,
            st.search_indexing,
            st.search_loading,
            st.search_error.clone(),
            st.search_open,
            st.index_status.clone(),
            st.index_busy,
            st.index_error.clone(),
        )
    };

    let active_tab = tabs_snapshot.get(active_tab_idx);
    let active_pane_idx = active_tab.map(|t| t.active_pane).unwrap_or(0);
    let active_view_mode = active_tab
        .and_then(|t| t.panes.get(t.active_pane))
        .map(|p| p.view_mode)
        .unwrap_or(ViewMode::Details);
    let active_hidden = active_tab
        .and_then(|t| t.panes.get(t.active_pane))
        .map(|p| p.show_hidden)
        .unwrap_or(false);
    let active_path = active_tab
        .and_then(|t| t.panes.get(t.active_pane))
        .map(|p| p.path.clone())
        .unwrap_or_default();
    let active_path_display = friendly_storage_path(&active_path);
    let active_total_items = active_tab
        .and_then(|t| t.panes.get(t.active_pane))
        .map(|p| {
            if p.total > 0 {
                p.total
            } else {
                p.entries.len()
            }
        })
        .unwrap_or(0);
    let active_selected_count = active_tab
        .and_then(|t| t.panes.get(t.active_pane))
        .map(|p| p.selected.len())
        .unwrap_or(0);
    let is_split = active_tab
        .map(|t| t.split && t.panes.len() == 2)
        .unwrap_or(false);
    let sync_nav_now = active_tab.map(|t| t.sync_nav).unwrap_or(false);
    let compare_mode_now = active_tab
        .map(|t| t.compare_mode)
        .unwrap_or(CompareMode::Off);
    let compare_result: CompareResult = if is_split {
        match active_tab {
            Some(tab) => compute_compare(&tab.panes[0], Some(&tab.panes[1]), compare_mode_now),
            None => CompareResult::default(),
        }
    } else {
        CompareResult::default()
    };

    let has_clipboard = clipboard_now.is_some();
    let clip_label = clipboard_now
        .as_ref()
        .map(|(paths, cut)| {
            format!(
                "{} {} item(s) on clipboard",
                if *cut { "Cut" } else { "Copied" },
                paths.len()
            )
        })
        .unwrap_or_default();
    let shelf_count = shelf_now.len();
    let shelf_bytes: u64 = shelf_now.iter().map(|s| s.size).sum();
    let tab_pos = active_tab_idx + 1;
    let tab_total = tabs_snapshot.len();

    let drives: Vec<FsRoot> = roots_snapshot
        .iter()
        .filter(|r| r.kind == "drive")
        .cloned()
        .collect();
    let user_roots: Vec<FsRoot> = roots_snapshot
        .iter()
        .filter(|r| r.kind == "user")
        .cloned()
        .collect();
    let workspace_roots: Vec<FsRoot> = roots_snapshot
        .iter()
        .filter(|r| r.kind == "workspace" || r.kind == "pinned")
        .cloned()
        .collect();
    let nas_roots: Vec<FsRoot> = roots_snapshot
        .iter()
        .filter(|r| r.kind == "nas")
        .cloned()
        .collect();

    let chip_name = "{name}";
    let chip_n = "{n}";
    let chip_n3 = "{n:03}";
    let chip_date = "{date}";
    let chip_ext = "{ext}";
    let pattern_hint = "e.g. IMG_{n:03}_{date}";
    let api_keys = api.clone();
    let api_tab_add = api.clone();
    let api_render_pane = api.clone();
    let api_open_q = api.clone();
    let api_ms_refresh = api.clone();
    let api_ms_hidden = api.clone();
    let api_ms_tab = api.clone();
    let api_back_btn = api.clone();
    let api_ptr = api.clone();
    let can_hist_back = active_tab
        .and_then(|t| t.panes.get(t.active_pane))
        .is_some_and(|p| p.history_idx > 0);
    let can_handle_back = mobile_tools_open()
        || mobile_search_open()
        || quick_look_now.is_some()
        || docs_view_open()
        || shelf_open_now
        || jobs_drawer_open_now
        || can_hist_back;

    rsx! {
        section {
            id: "fs-explorer-root",
            "data-can-handle-back": if can_handle_back { "1" } else { "0" },
            class: {
                let mut c = String::from("workspace-page fs-explorer");
                if mobile_tools_open() { c.push_str(" is-mobile-tools-open"); }
                if address_bar_open() { c.push_str(" is-address-open"); }
                if mobile_search_open() { c.push_str(" is-search-open"); }
                c
            },
            tabindex: "0",
            onmounted: move |e| {
                spawn(async move {
                    let _ = e.set_focus(true).await;
                });
            },
            ondragover: move |e| {
                e.prevent_default();
                quick_drag_over.set(true);
            },
            ondragleave: move |_| {
                quick_drag_over.set(false);
            },
            ondrop: move |e| {
                e.prevent_default();
                quick_drag_over.set(false);
                quick_share_files.call(e.files());
            },
            ontouchstart: move |e: TouchEvent| {
                if !mobile_tools_open() && state.read().quick_look.is_none() {
                    if let Some(t) = e.data().touches().first() {
                        let c = t.client_coordinates();
                        if state.read().active_pane().is_some_and(|p| p.scroll_top <= 2.0) {
                            ptr_start_y.set(Some(c.y));
                        }
                    }
                }
            },
            ontouchend: move |e: TouchEvent| {
                if let (Some(sy), Some(t)) = (ptr_start_y(), e.data().touches_changed().first()) {
                    let dy = t.client_coordinates().y - sy;
                    if dy > 78.0 && state.read().active_pane().is_some_and(|p| p.scroll_top <= 2.0) {
                        let _ = document::eval("if (navigator.vibrate) navigator.vibrate(12);");
                        refresh_pane(state, api_ptr.clone(), active_tab_idx, active_pane_idx);
                    }
                }
                ptr_start_y.set(None);
            },
            onmousemove: move |e: MouseEvent| {
                update_resize(state, ui, e.client_coordinates().x);
            },
            onmouseup: move |_| {
                finish_resize(state, ui);
            },
            onmouseleave: move |_| {
                finish_resize(state, ui);
            },
            onkeydown: move |e: KeyboardEvent| {
                let mods = e.modifiers();
                let ctrl = mods.contains(Modifiers::CONTROL) || mods.contains(Modifiers::META);
                let shift = mods.contains(Modifiers::SHIFT);
                let alt = mods.contains(Modifiers::ALT);
                let key = e.key();
                if ctrl {
                    if let Key::Character(c) = &key {
                        match c.to_lowercase().as_str() {
                            "c" => {
                                e.prevent_default();
                                copy_selected.call(false);
                            }
                            "x" => {
                                e.prevent_default();
                                copy_selected.call(true);
                            }
                            "v" => {
                                e.prevent_default();
                                paste_into_active.call(());
                            }
                            "z" => {
                                e.prevent_default();
                                if shift {
                                    do_redo.call(());
                                } else {
                                    do_undo.call(());
                                }
                            }
                            "y" => {
                                e.prevent_default();
                                do_redo.call(());
                            }
                            "a" => {
                                e.prevent_default();
                                select_all_cb.call(());
                            }
                            "l" => {
                                e.prevent_default();
                                focus_active_address.call(());
                            }
                            "t" => {
                                e.prevent_default();
                                new_tab(state, api_keys.clone(), None);
                            }
                            "f" => {
                                e.prevent_default();
                                focus_element_by_id("fs-search-input");
                            }
                            "w" => {
                                e.prevent_default();
                                let idx = state.peek().active_tab;
                                close_tab(state, api_keys.clone(), idx);
                            }
                            "n" if shift => {
                                e.prevent_default();
                                open_new_folder.call(());
                            }
                            "h" if shift => {
                                e.prevent_default();
                                toggle_hidden_cb.call(());
                            }
                            _ => {}
                        }
                    }
                    return;
                }
                if alt {
                    match key {
                        Key::ArrowLeft => {
                            e.prevent_default();
                            go_history_cb.call(-1);
                        }
                        Key::ArrowRight => {
                            e.prevent_default();
                            go_history_cb.call(1);
                        }
                        Key::ArrowUp => {
                            e.prevent_default();
                            go_up_cb.call(());
                        }
                        _ => {}
                    }
                    return;
                }
                match key {
                    Key::Character(ref c) if c == " " => {
                        e.prevent_default();
                        toggle_quick_look.call(());
                    }
                    Key::Delete => {
                        e.prevent_default();
                        delete_selected.call(shift);
                    }
                    Key::Backspace => {
                        e.prevent_default();
                        go_history_cb.call(-1);
                    }
                    Key::F2 => {
                        e.prevent_default();
                        open_rename.call(());
                    }
                    Key::F3 => {
                        e.prevent_default();
                        toggle_split_cb.call(());
                    }
                    Key::F5 => {
                        e.prevent_default();
                        refresh_active.call(());
                    }
                    Key::Escape => {
                        let quick_open = state.peek().quick_look.is_some();
                        let search_shown = state.peek().search_open;
                        let modal_open = ui.peek().modal.is_some();
                        let modal_busy_now = ui.peek().modal_busy;
                        let batch_open = ui.peek().batch.is_some();
                        let batch_busy_now = ui
                            .peek()
                            .batch
                            .as_ref()
                            .map(|b| b.busy)
                            .unwrap_or(false);
                        let transfer_open = ui.peek().transfer.is_some();
                        if quick_open {
                            state.write().quick_look = None;
                        } else if modal_open {
                            if !modal_busy_now {
                                ui.write().modal = None;
                            }
                        } else if batch_open {
                            if !batch_busy_now {
                                ui.write().batch = None;
                            }
                        } else if transfer_open {
                            ui.write().transfer = None;
                        } else if search_shown {
                            clear_search.call(());
                        } else {
                            let mut st = state.write();
                            if let Some(p) = st.active_pane_mut() {
                                p.selected.clear();
                            }
                        }
                    }
                    Key::Enter => {
                        e.prevent_default();
                        open_selected.call(());
                    }
                    _ => {}
                }
            },

            // ---- Tab strip ----
            if quick_drag_over() {
                div { class: "fs-quick-drop-overlay",
                    div { class: "fs-quick-drop-card",
                        Icon { kind: IconKind::Share, size: 34 }
                        strong { "Drop files to Quick Share" }
                        span { "Instant LAN QR download card · up to 25 files" }
                    }
                }
            }

            div { class: "fs-tabs-bar",
                div { class: "fs-tabs",
                    for (i, tab) in tabs_snapshot.iter().enumerate() {
                        {
                            let title = tab.title();
                            let pinned = tab.pinned;
                            let is_active = i == active_tab_idx;
                            let tab_cls = match (is_active, pinned) {
                                (true, true) => "fs-tab active pinned",
                                (true, false) => "fs-tab active",
                                (false, true) => "fs-tab pinned",
                                (false, false) => "fs-tab",
                            };
                            let api_tab_mid = api.clone();
                            let api_tab_close = api.clone();
                            rsx! {
                                div {
                                    key: "tab-{tab.id}",
                                    class: "{tab_cls}",
                                    title: "{title}",
                                    onclick: move |_| activate_tab(state, i),
                                    onmousedown: move |e: MouseEvent| {
                                        if e.trigger_button() == Some(MouseButton::Auxiliary) {
                                            e.prevent_default();
                                            e.stop_propagation();
                                            close_tab(state, api_tab_mid.clone(), i);
                                        }
                                    },
                                    button {
                                        class: if pinned { "fs-tab-pin active" } else { "fs-tab-pin" },
                                        r#type: "button",
                                        title: if pinned { "Unpin tab" } else { "Pin tab" },
                                        onclick: move |e: MouseEvent| {
                                            e.stop_propagation();
                                            toggle_tab_pin(state, i);
                                        },
                                        Icon { kind: IconKind::Link, size: 12 }
                                    }
                                    span { class: "fs-tab-title", "{title}" }
                                    button {
                                        class: "fs-tab-close",
                                        r#type: "button",
                                        title: "Close tab (Ctrl+W)",
                                        onclick: move |e: MouseEvent| {
                                            e.stop_propagation();
                                            close_tab(state, api_tab_close.clone(), i);
                                        },
                                        Icon { kind: IconKind::Close, size: 12 }
                                    }
                                }
                            }
                        }
                    }
                }
                button {
                    class: "fs-tab-add",
                    r#type: "button",
                    title: "New tab (Ctrl+T)",
                    onclick: move |_| new_tab(state, api_tab_add.clone(), None),
                    Icon { kind: IconKind::Plus, size: 14 }
                }
                span { class: "fs-tabs-spacer" }
            }

            // ---- Title row ----
            div { class: "fs-title-row",
                button {
                    class: "icon-button fs-mob-back-btn",
                    r#type: "button",
                    aria_label: "Back to Home",
                    onclick: move |_| {
                        nav_back_home.push(crate::app::Route::Home {});
                    },
                    Icon { kind: IconKind::ChevronLeft, size: 20 }
                }
                div { class: "fs-title-left",
                    div { class: "fs-title-inline",
                        h1 { "File Manager" }
                    }
                    span { class: "fs-title-path", title: "{active_path_display}",
                        if active_total_items > 0 {
                            if active_total_items == 1 { "1 item in total" } else { "{active_total_items} items in total" }
                        } else {
                            "{active_path_display}"
                        }
                    }
                }
                div { class: "fs-mob-header-actions",
                    button {
                        class: if plus_menu_open() { "icon-button fs-mob-circle-btn active" } else { "icon-button fs-mob-circle-btn" },
                        r#type: "button",
                        title: "New folder or add files",
                        aria_label: "Create or add files",
                        onclick: move |_| {
                            mobile_tools_open.set(false);
                            plus_menu_open.set(!plus_menu_open());
                        },
                        Icon { kind: IconKind::Plus, size: 19 }
                    }
                    button {
                        class: if mobile_tools_open() { "icon-button fs-mob-circle-btn active" } else { "icon-button fs-mob-circle-btn" },
                        r#type: "button",
                        title: "Search & tools",
                        aria_label: "Search",
                        onclick: move |_| {
                            plus_menu_open.set(false);
                            mobile_tools_open.set(true);
                        },
                        Icon { kind: IconKind::Search, size: 18 }
                    }
                    button {
                        class: if mobile_tools_open() { "icon-button fs-mob-circle-btn active" } else { "icon-button fs-mob-circle-btn" },
                        r#type: "button",
                        title: if mobile_tools_open() { "Hide tools" } else { "Tools & options" },
                        aria_label: if mobile_tools_open() { "Hide tools" } else { "Tools & options" },
                        onclick: move |_| {
                            plus_menu_open.set(false);
                            mobile_tools_open.set(!mobile_tools_open());
                        },
                        if mobile_tools_open() {
                            Icon { kind: IconKind::Close, size: 18 }
                        } else {
                            span { class: "gdoc-dots", "⋮" }
                        }
                    }
                }
                if plus_menu_open() {
                    div {
                        class: "fs-plus-backdrop",
                        onclick: move |_| plus_menu_open.set(false),
                    }
                    div {
                        class: "fs-plus-menu",
                        role: "menu",
                        button {
                            class: "fs-plus-item",
                            r#type: "button",
                            onclick: move |_| {
                                plus_menu_open.set(false);
                                open_new_folder.call(());
                            },
                            "New folder"
                        }
                        button {
                            class: "fs-plus-item",
                            r#type: "button",
                            onclick: move |_| {
                                plus_menu_open.set(false);
                                let _ = document::eval(
                                    "var inp=document.getElementById('fs-add-files-input');if(inp)inp.click();",
                                );
                            },
                            "Add files"
                        }
                    }
                }
                div { class: "fs-title-actions",
                    button {
                        class: if address_bar_open() { "button secondary fs-btn active" } else { "button secondary fs-btn" },
                        r#type: "button",
                        title: "Edit / paste path",
                        onclick: move |_| address_bar_open.set(!address_bar_open()),
                        Icon { kind: IconKind::Edit, size: 14 }
                        span { "Path" }
                    }
                    button {
                        class: "btn-secondary fs-btn",
                        r#type: "button",
                        disabled: !journal_now.can_undo,
                        title: journal_now.undo_label.clone().unwrap_or_else(|| "Nothing to undo".to_string()),
                        onclick: move |_| do_undo.call(()),
                        Icon { kind: IconKind::Undo, size: 15 }
                        span { "Undo" }
                    }
                    button {
                        class: "btn-secondary fs-btn",
                        r#type: "button",
                        disabled: !journal_now.can_redo,
                        title: journal_now.redo_label.clone().unwrap_or_else(|| "Nothing to redo".to_string()),
                        onclick: move |_| do_redo.call(()),
                        span { "Redo" }
                        Icon { kind: IconKind::Redo, size: 15 }
                    }
                    label {
                        class: "btn-secondary fs-btn fs-quick-share-btn",
                        title: "Quick Share files over LAN with an instant QR card",
                        Icon { kind: IconKind::Share, size: 15 }
                        span { if ui_now.transfer_busy { "Preparing…" } else { "Quick Share" } }
                        input {
                            id: "fs-quick-share-input",
                            class: "sr-only",
                            r#type: "file",
                            multiple: true,
                            tabindex: "-1",
                            aria_hidden: "true",
                            onchange: move |ev| {
                                let files = ev.files();
                                let _ = document::eval(
                                    "var el=document.getElementById('fs-quick-share-input');if(el)el.value='';",
                                );
                                quick_share_files.call(files);
                            },
                        }
                    }
                    button {
                        class: "btn-primary fs-btn",
                        r#type: "button",
                        onclick: move |_| open_new_folder.call(()),
                        Icon { kind: IconKind::Plus, size: 15 }
                        span { "New Folder" }
                    }
                    button {
                        class: if shelf_open_now { "btn-secondary fs-btn active" } else { "btn-secondary fs-btn" },
                        r#type: "button",
                        title: "Toggle File Shelf staging tray",
                        onclick: move |_| toggle_shelf.call(()),
                        Icon { kind: IconKind::Archive, size: 15 }
                        span { "Shelf" }
                        if shelf_count > 0 {
                            span { class: "fs-badge", "{shelf_count}" }
                        }
                    }
                    button {
                        class: if jobs_active_now > 0 { "btn-secondary fs-btn fs-jobs-btn active" } else { "btn-secondary fs-btn fs-jobs-btn" },
                        r#type: "button",
                        title: "Toggle Background Jobs drawer",
                        onclick: move |_| toggle_jobs.call(()),
                        Icon { kind: IconKind::Jobs, size: 15 }
                        span { "Jobs" }
                        if jobs_active_now > 0 {
                            span { class: "fs-badge active", "{jobs_active_now}" }
                        }
                    }
                }
            }

            // ---- Sidebar + main ----
            div { class: "fs-layout",
                aside { class: "fs-sidebar",
                    div { class: "fs-sidebar-head",
                        span { "Places" }
                        button {
                            class: "fs-link-btn",
                            r#type: "button",
                            title: "Pin a folder to the sidebar",
                            onclick: move |_| pin_folder.call(()),
                            "+ Pin"
                        }
                    }
                    if !drives.is_empty() {
                        div { class: "fs-sidebar-section",
                            div { class: "fs-sidebar-title", "Drives" }
                            for root in drives.iter() {
                                { root_item(root, active_path == root.path, navigate_active) }
                            }
                        }
                    }
                    if !user_roots.is_empty() {
                        div { class: "fs-sidebar-section",
                            div { class: "fs-sidebar-title", "User Folders" }
                            for root in user_roots.iter() {
                                { root_item(root, active_path == root.path, navigate_active) }
                            }
                        }
                    }
                    if !workspace_roots.is_empty() {
                        div { class: "fs-sidebar-section",
                            div { class: "fs-sidebar-title", "Workspaces" }
                            for root in workspace_roots.iter() {
                                { root_item(root, active_path == root.path, navigate_active) }
                            }
                        }
                    }
                    if !nas_roots.is_empty() {
                        div { class: "fs-sidebar-section",
                            div { class: "fs-sidebar-title", "Network Shares" }
                            for root in nas_roots.iter() {
                                { root_item(root, active_path.starts_with(&root.path), navigate_active) }
                            }
                        }
                    }
                }

                div { class: "fs-main",
                    // ---- Phase C: search bar, filter chips + results/index panel ----
                    div { class: "fs-search-row",
                        div { class: "fs-search-box",
                            Icon { kind: IconKind::Search, size: 15, class: "fs-search-icon".to_string() }
                            input {
                                id: "fs-search-input",
                                class: "input fs-search-input",
                                r#type: "text",
                                spellcheck: "false",
                                autocomplete: "off",
                                placeholder: "Search this folder — type:video ext:mkv size:>100mb modified:today content:needle",
                                value: "{search_query_now}",
                                oninput: move |e| search_changed.call(e.value()),
                                onkeydown: move |e: KeyboardEvent| {
                                    match e.key() {
                                        Key::Escape => {
                                            e.prevent_default();
                                            e.stop_propagation();
                                            clear_search.call(());
                                        }
                                        Key::Enter => {
                                            e.prevent_default();
                                            e.stop_propagation();
                                            run_search.call(());
                                        }
                                        _ => e.stop_propagation(),
                                    }
                                },
                            }
                            if !search_query_now.is_empty() {
                                button {
                                    class: "fs-search-clear",
                                    r#type: "button",
                                    title: "Clear search",
                                    onclick: move |_| clear_search.call(()),
                                    Icon { kind: IconKind::Close, size: 12 }
                                }
                            }
                        }
                        div { class: "fs-filter-chips",
                            span { class: "fs-filter-label", "Filters" }
                            for (label, token) in [
                                ("Video", "type:video"),
                                ("PDF", "type:pdf"),
                                ("Image", "type:image"),
                                ("Audio", "type:audio"),
                                ("MKV", "ext:mkv"),
                                (">100 MB", "size:>100mb"),
                                ("Today", "modified:today"),
                                ("Folders", "type:folder"),
                            ] {
                                button {
                                    key: "chip-{token}",
                                    class: "fs-chip",
                                    r#type: "button",
                                    onclick: move |_| append_filter.call(token),
                                    "{label}"
                                }
                            }
                        }
                    }
                    if search_open_now {
                        div { class: "fs-search-panel",
                            div { class: "fs-search-head",
                                span { class: "fs-search-title", "Search" }
                                if let Some(err) = search_error_now.clone() {
                                    span { class: "fs-search-error", "{err}" }
                                } else if search_loading_now {
                                    span { class: "fs-search-meta", "Searching…" }
                                } else if search_indexing_now {
                                    span { class: "fs-search-meta", "Building index…" }
                                } else {
                                    span { class: "fs-search-meta", "{search_total_now} match(es)" }
                                    if search_truncated_now {
                                        span { class: "fs-search-warn", "Results truncated — refine your query" }
                                    }
                                    if !search_source_now.is_empty() {
                                        span {
                                            class: if search_source_now == "index" { "fs-search-source index" } else { "fs-search-source" },
                                            if search_source_now == "index" { "Local index" } else { "Live scan" }
                                        }
                                    }
                                }
                                span { class: "fs-status-spacer" }
                                button {
                                    class: "fs-link-btn",
                                    r#type: "button",
                                    onclick: move |_| clear_search.call(()),
                                    "Close"
                                }
                            }
                            if search_error_now.is_none()
                                && search_results_now.is_empty()
                                && !search_loading_now
                                && !search_indexing_now
                            {
                                div { class: "fs-search-empty",
                                    "No files or folders match this query in the current folder."
                                }
                            } else if !search_results_now.is_empty() {
                                div { class: "fs-search-results",
                                    for entry in search_results_now.iter() {
                                        {
                                            let e = entry.clone();
                                            let e_path = e.path.clone();
                                            let e_path_display = friendly_storage_path(&e_path);
                                            let e_name = e.name.clone();
                                            let is_dir = e.is_dir;
                                            let kind = e.kind.clone();
                                            let size_label = if is_dir {
                                                "Folder".to_string()
                                            } else {
                                                format_bytes(e.size)
                                            };
                                            rsx! {
                                                div {
                                                    key: "search-{e_path}",
                                                    class: "fs-search-item",
                                                    title: "{e_path_display}",
                                                    onclick: move |_| open_search_result.call(e.clone()),
                                                    Icon { kind: kind_icon(&kind, is_dir), size: 16 }
                                                    span { class: "fs-search-name", "{e_name}" }
                                                    span { class: "fs-search-path", "{e_path_display}" }
                                                    span { class: "fs-search-size", "{size_label}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            div { class: "fs-index-bar",
                                {
                                    let status_line = match &index_status_now {
                                        None => "Index status unavailable".to_string(),
                                        Some(s) if s.building => {
                                            format!("Index building… {} entries scanned", s.progress)
                                        }
                                        Some(s) if s.enabled => format!(
                                            "Local index on · {} entries{}",
                                            s.entry_count,
                                            if s.truncated { " (truncated)" } else { "" }
                                        ),
                                        Some(_) => {
                                            "Local index off · searches scan the current folder live"
                                                .to_string()
                                        }
                                    };
                                    let index_enabled =
                                        index_status_now.as_ref().map(|s| s.enabled).unwrap_or(false);
                                    let index_building =
                                        index_status_now.as_ref().map(|s| s.building).unwrap_or(false);
                                    let index_err = index_error_now.clone().or_else(|| {
                                        index_status_now.as_ref().and_then(|s| s.error.clone())
                                    });
                                    rsx! {
                                        span { class: "fs-index-status", "{status_line}" }
                                        if let Some(err) = index_err {
                                            span { class: "fs-index-error", "{err}" }
                                        }
                                        span { class: "fs-status-spacer" }
                                        if !index_enabled {
                                            button {
                                                class: "fs-action-btn",
                                                r#type: "button",
                                                disabled: index_busy_now,
                                                title: "Opt in to index the active local folder in the background",
                                                onclick: move |_| enable_index.call(()),
                                                Icon { kind: IconKind::Layers, size: 13 }
                                                span { "Enable index" }
                                            }
                                        } else {
                                            button {
                                                class: "fs-action-btn",
                                                r#type: "button",
                                                disabled: index_busy_now || index_building,
                                                title: "Rebuild the local filename index",
                                                onclick: move |_| rebuild_index.call(()),
                                                Icon { kind: IconKind::Refresh, size: 13 }
                                                span { "Rebuild" }
                                            }
                                            button {
                                                class: "fs-action-btn",
                                                r#type: "button",
                                                disabled: index_busy_now || index_building,
                                                title: "Disable the local filename index",
                                                onclick: move |_| disable_index.call(()),
                                                Icon { kind: IconKind::Close, size: 13 }
                                                span { "Disable" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Split view bar ----
                    if is_split {
                        div { class: "fs-split-bar",
                            button {
                                class: if sync_nav_now { "fs-view-btn active" } else { "fs-view-btn" },
                                r#type: "button",
                                title: "Sync navigation between both panes",
                                onclick: move |_| toggle_sync_nav.call(()),
                                Icon { kind: IconKind::Link, size: 14 }
                                span { "Sync Nav" }
                            }
                            div { class: "fs-compare-group",
                                span { class: "fs-compare-label", "Compare" }
                                select {
                                    class: "input fs-compare-select",
                                    title: "Folder compare highlight mode",
                                    value: "{compare_mode_now.as_str()}",
                                    onchange: move |e| {
                                        let mode = match e.value().as_str() {
                                            "only_left" => CompareMode::OnlyLeft,
                                            "only_right" => CompareMode::OnlyRight,
                                            "newer" => CompareMode::Newer,
                                            "size_differs" => CompareMode::SizeDiffers,
                                            _ => CompareMode::Off,
                                        };
                                        set_compare.call(mode);
                                    },
                                    option { value: "off", "Off" }
                                    option { value: "only_left", "Only in left" }
                                    option { value: "only_right", "Only in right" }
                                    option { value: "newer", "Newer" }
                                    option { value: "size_differs", "Size differs" }
                                }
                            }
                            if compare_mode_now != CompareMode::Off {
                                span { class: "fs-compare-counts",
                                    "Only left {compare_result.only_left} · Only right {compare_result.only_right} · Newer {compare_result.newer} · Size differs {compare_result.size_differs}"
                                }
                            }
                            span { class: "fs-status-spacer" }
                            button {
                                class: "fs-action-btn",
                                r#type: "button",
                                disabled: active_selected_count == 0,
                                title: "Copy selected items to the other pane",
                                onclick: move |_| copy_move_to_other.call(false),
                                Icon { kind: IconKind::Layers, size: 14 }
                                span { "Copy → Other" }
                            }
                            button {
                                class: "fs-action-btn",
                                r#type: "button",
                                disabled: active_selected_count == 0,
                                title: "Move selected items to the other pane",
                                onclick: move |_| copy_move_to_other.call(true),
                                Icon { kind: IconKind::ArrowUpRight, size: 14 }
                                span { "Move → Other" }
                            }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                title: "Close split view (F3)",
                                onclick: move |_| toggle_split_cb.call(()),
                                Icon { kind: IconKind::Close, size: 15 }
                            }
                        }
                    }

                    // ---- Action toolbar (contextual: shown when 1+ item selected or clipboard active) ----
                    div { class: if active_selected_count > 0 || has_clipboard { "fs-action-row is-visible" } else { "fs-action-row is-hidden-empty" },
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Rename (F2)",
                            onclick: move |_| open_rename.call(()),
                            Icon { kind: IconKind::Edit, size: 15 }
                            span { "Rename" }
                        }
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Batch Rename selected items",
                            onclick: move |_| open_batch_rename.call(()),
                            Icon { kind: IconKind::Sliders, size: 15 }
                            span { "Batch Rename" }
                        }
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Copy (Ctrl+C)",
                            onclick: move |_| copy_selected.call(false),
                            Icon { kind: IconKind::File, size: 15 }
                            span { "Copy" }
                        }
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Cut (Ctrl+X)",
                            onclick: move |_| copy_selected.call(true),
                            Icon { kind: IconKind::Scissors, size: 15 }
                            span { "Cut" }
                        }
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: !has_clipboard,
                            title: "Paste (Ctrl+V)",
                            onclick: move |_| paste_into_active.call(()),
                            Icon { kind: IconKind::Layers, size: 15 }
                            span { "Paste" }
                        }
                        button {
                            class: "fs-action-btn danger",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Move to Recycle Bin (Delete) · Shift+Delete for permanent",
                            onclick: move |_| delete_selected.call(false),
                            Icon { kind: IconKind::Trash, size: 15 }
                            span { "Delete" }
                        }
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Quick Look (Space)",
                            onclick: move |_| toggle_quick_look.call(()),
                            Icon { kind: IconKind::Eye, size: 15 }
                            span { "Quick Look" }
                        }
                        if active_path.contains("::") {
                            button {
                                class: "fs-action-btn",
                                r#type: "button",
                                title: if active_selected_count > 0 { "Extract selected archive entries to a folder" } else { "Extract all archive entries to a folder" },
                                onclick: move |_| extract_archive_cb.call(()),
                                Icon { kind: IconKind::Download, size: 15 }
                                span { if active_selected_count > 0 { "Extract Selected" } else { "Extract All" } }
                            }
                        }
                        button {
                            class: "fs-action-btn",
                            r#type: "button",
                            disabled: active_selected_count == 0,
                            title: "Add selected items to the File Shelf",
                            onclick: move |_| add_to_shelf.call(()),
                            Icon { kind: IconKind::Archive, size: 15 }
                            span { "Add to Shelf" }
                        }
                        button {
                            class: "fs-action-btn fs-quick-action",
                            r#type: "button",
                            disabled: active_selected_count == 0 || ui_now.transfer_busy,
                            title: "Quick Share selected files over LAN (QR / PIN)",
                            onclick: move |_| quick_share_selected.call(()),
                            Icon { kind: IconKind::Share, size: 15 }
                            span { if ui_now.transfer_busy { "Preparing…" } else { "Quick Share" } }
                        }
                    }

                    // ---- Panes ----
                    div { class: if is_split { "fs-panes split" } else { "fs-panes" },
                        if let Some(tab) = active_tab {
                            for (pi, pane) in tab.panes.iter().enumerate() {
                                {
                                    let is_active = pi == tab.active_pane;
                                    let pane_cls = if is_split {
                                        if is_active { "fs-pane active" } else { "fs-pane" }
                                    } else {
                                        "fs-pane"
                                    };
                                    rsx! {
                                        div {
                                            key: "pane-{pane.id}",
                                            class: "{pane_cls}",
                                            onclick: move |_| activate_pane.call(pi),
                                            {
                                                render_pane(
                                                    state,
                                                    ui,
                                                    api_render_pane.clone(),
                                                    active_tab_idx,
                                                    pi,
                                                    pane,
                                                    &compare_result,
                                                    is_active,
                                                    is_split,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "empty-panel",
                                p { "Loading…" }
                            }
                        }
                    }

                    // ---- Global status bar ----
                    div { class: "fs-status-bar fs-global-status",
                        span { "Tab {tab_pos} / {tab_total}" }
                        if !clip_label.is_empty() {
                            span { class: "fs-status-sep", "·" }
                            span { "{clip_label}" }
                        }
                        if shelf_count > 0 {
                            span { class: "fs-status-sep", "·" }
                            span { "Shelf: {shelf_count} item(s)" }
                        }
                        if jobs_active_now > 0 {
                            span { class: "fs-status-sep", "·" }
                            span { "{jobs_active_now} active job(s)" }
                        }
                        span { class: "fs-status-spacer" }
                        span { class: "fs-status-hint",
                            "Ctrl+T new tab · Ctrl+W close · F3 split · Ctrl+L address · Space Quick Look"
                        }
                    }

                    // ---- Mobile frosted floating selection bars (matches Trash & reference design) ----
                    if active_selected_count > 0 {
                        div { class: "fs-mob-sel-top",
                            button {
                                class: "trash-pill-btn",
                                r#type: "button",
                                onclick: move |_| {
                                    mobile_sel_more_open.set(false);
                                    let mut st = state.write();
                                    let t_idx = st.active_tab;
                                    if let Some(tab) = st.tabs.get_mut(t_idx) {
                                        let p_idx = tab.active_pane;
                                        if let Some(pane) = tab.panes.get_mut(p_idx) {
                                            pane.selected.clear();
                                        }
                                    }
                                },
                                "Cancel"
                            }
                            span { class: "trash-sel-count",
                                if active_selected_count == 1 {
                                    "1 selected"
                                } else {
                                    "{active_selected_count} selected"
                                }
                            }
                            button {
                                class: "trash-pill-btn",
                                r#type: "button",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    let t_idx = st.active_tab;
                                    if let Some(tab) = st.tabs.get_mut(t_idx) {
                                        let p_idx = tab.active_pane;
                                        if let Some(pane) = tab.panes.get_mut(p_idx) {
                                            let all_selected = !pane.entries.is_empty()
                                                && pane.selected.len() == pane.entries.len();
                                            pane.selected.clear();
                                            if !all_selected {
                                                for e in &pane.entries {
                                                    pane.selected.insert(e.path.clone());
                                                }
                                            }
                                        }
                                    }
                                },
                                "Select all"
                            }
                        }

                        div { class: "fs-mob-sel-wrap",
                            if mobile_sel_more_open() {
                                div {
                                    class: "fs-mob-sel-more",
                                    role: "menu",
                                    onclick: move |e| e.stop_propagation(),
                                    button {
                                        class: "lf-popover-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_sel_more_open.set(false);
                                            open_rename.call(());
                                        },
                                        span { "Rename" }
                                    }
                                    button {
                                        class: "lf-popover-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_sel_more_open.set(false);
                                            open_batch_rename.call(());
                                        },
                                        span { "Batch Rename" }
                                    }
                                    button {
                                        class: "lf-popover-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_sel_more_open.set(false);
                                            toggle_quick_look.call(());
                                        },
                                        span { "Quick Look" }
                                    }
                                    button {
                                        class: "lf-popover-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_sel_more_open.set(false);
                                            quick_share_selected.call(());
                                        },
                                        span { "Quick Share" }
                                    }
                                    if has_clipboard {
                                        div { class: "lf-popover-divider" }
                                        button {
                                            class: "lf-popover-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                mobile_sel_more_open.set(false);
                                                paste_into_active.call(());
                                            },
                                            span { "Paste here" }
                                        }
                                    }
                                    if active_path.contains("::") {
                                        div { class: "lf-popover-divider" }
                                        button {
                                            class: "lf-popover-item",
                                            r#type: "button",
                                            onclick: move |_| {
                                                mobile_sel_more_open.set(false);
                                                extract_archive_cb.call(());
                                            },
                                            span { "Extract" }
                                        }
                                    }
                                }
                            }
                            div { class: "fs-mob-sel-bar",
                                button {
                                    class: "trash-float-btn",
                                    r#type: "button",
                                    onclick: move |_| {
                                        mobile_sel_more_open.set(false);
                                        copy_selected.call(false);
                                    },
                                    Icon { kind: IconKind::File, size: 19 }
                                    span { "Copy" }
                                }
                                button {
                                    class: "trash-float-btn",
                                    r#type: "button",
                                    onclick: move |_| {
                                        mobile_sel_more_open.set(false);
                                        copy_selected.call(true);
                                    },
                                    Icon { kind: IconKind::Scissors, size: 19 }
                                    span { "Move" }
                                }
                                button {
                                    class: "trash-float-btn",
                                    r#type: "button",
                                    onclick: move |_| {
                                        mobile_sel_more_open.set(false);
                                        add_to_shelf.call(());
                                    },
                                    Icon { kind: IconKind::Archive, size: 19 }
                                    span { "Shelf" }
                                }
                                button {
                                    class: "trash-float-btn is-danger",
                                    r#type: "button",
                                    onclick: move |_| {
                                        mobile_sel_more_open.set(false);
                                        delete_selected.call(false);
                                    },
                                    Icon { kind: IconKind::Trash, size: 19 }
                                    span { "Delete" }
                                }
                                button {
                                    class: "trash-float-btn",
                                    r#type: "button",
                                    aria_label: "More options",
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        mobile_sel_more_open.set(!mobile_sel_more_open());
                                    },
                                    Icon { kind: IconKind::MoreVertical, size: 19 }
                                    span { "More" }
                                }
                            }
                        }
                    }
                }
            }

            // ---- File Shelf staging tray ----
            if shelf_open_now {
                div { class: "fs-shelf",
                    onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                    div { class: "fs-shelf-head",
                        div { class: "fs-shelf-title",
                            Icon { kind: IconKind::Archive, size: 16 }
                            span { "File Shelf" }
                            span { class: "fs-badge", "{shelf_count}" }
                            if shelf_bytes > 0 {
                                span { class: "fs-shelf-meta", "{format_bytes(shelf_bytes)}" }
                            }
                        }
                        span { class: "fs-status-spacer" }
                        button {
                            class: "fs-link-btn",
                            r#type: "button",
                            disabled: shelf_count == 0,
                            onclick: move |_| shelf_clear.call(()),
                            "Clear all"
                        }
                        button {
                            class: "icon-button sm",
                            r#type: "button",
                            title: "Close shelf",
                            onclick: move |_| {
                                state.write().shelf_open = false;
                            },
                            Icon { kind: IconKind::Close, size: 15 }
                        }
                    }
                    if shelf_now.is_empty() {
                        div { class: "fs-shelf-empty",
                            "Shelf is empty. Select files in any folder and click “Add to Shelf” to stage them here."
                        }
                    } else {
                        div { class: "fs-shelf-items",
                            for item in shelf_now.iter() {
                                {
                                    let item = item.clone();
                                    let path_for_remove = item.path.clone();
                                    let item_path_display = friendly_storage_path(&item.path);
                                    let cls = if item.exists {
                                        "fs-shelf-item"
                                    } else {
                                        "fs-shelf-item missing"
                                    };
                                    let meta = if !item.exists {
                                        "Missing".to_string()
                                    } else if item.is_dir {
                                        "Folder".to_string()
                                    } else {
                                        format_bytes(item.size)
                                    };
                                    rsx! {
                                        div { key: "{item.path}", class: "{cls}", title: "{item_path_display}",
                                            Icon {
                                                kind: if item.is_dir { IconKind::Folder } else { IconKind::File },
                                                size: 14
                                            }
                                            span { class: "fs-shelf-name", "{item.name}" }
                                            span { class: "fs-shelf-size", "{meta}" }
                                            button {
                                                class: "fs-shelf-remove",
                                                r#type: "button",
                                                title: "Remove from shelf",
                                                onclick: move |_| shelf_remove_one.call(path_for_remove.clone()),
                                                Icon { kind: IconKind::Close, size: 11 }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "fs-shelf-controls",
                        div { class: "fs-shelf-dest",
                            input {
                                class: "input fs-shelf-input",
                                r#type: "text",
                                spellcheck: "false",
                                autocomplete: "off",
                                placeholder: "Destination folder for Copy / Move / ZIP",
                                value: "{ui_now.shelf_dest}",
                                oninput: move |e| ui.write().shelf_dest = e.value(),
                                onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                            }
                            button {
                                class: "fs-link-btn",
                                r#type: "button",
                                title: "Use the active pane's folder as destination",
                                onclick: move |_| use_active_dest.call(()),
                                "Use active folder"
                            }
                        }
                        div { class: "fs-shelf-actions",
                            button {
                                class: "btn-secondary fs-btn",
                                r#type: "button",
                                disabled: shelf_count == 0 || ui_now.shelf_busy,
                                title: "Copy shelf items to the destination",
                                onclick: move |_| shelf_copy_move.call(false),
                                Icon { kind: IconKind::Layers, size: 14 }
                                span { "Copy" }
                            }
                            button {
                                class: "btn-secondary fs-btn",
                                r#type: "button",
                                disabled: shelf_count == 0 || ui_now.shelf_busy,
                                title: "Move shelf items to the destination",
                                onclick: move |_| shelf_copy_move.call(true),
                                Icon { kind: IconKind::ArrowUpRight, size: 14 }
                                span { "Move" }
                            }
                            input {
                                class: "input fs-shelf-zip-name",
                                r#type: "text",
                                spellcheck: "false",
                                autocomplete: "off",
                                placeholder: "ZIP name (optional)",
                                value: "{ui_now.shelf_zip_name}",
                                oninput: move |e| ui.write().shelf_zip_name = e.value(),
                                onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                            }
                            button {
                                class: "btn-secondary fs-btn",
                                r#type: "button",
                                disabled: shelf_count == 0 || ui_now.shelf_busy,
                                title: "Create a ZIP archive of the shelf in the destination folder",
                                onclick: move |_| shelf_zip.call(()),
                                Icon { kind: IconKind::Archive, size: 14 }
                                span { "ZIP" }
                            }
                            select {
                                class: "input fs-shelf-format",
                                title: "Convert shelf files",
                                value: "{ui_now.shelf_convert_format}",
                                onchange: move |e| ui.write().shelf_convert_format = e.value(),
                                onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
                                option { value: "", "Convert: Auto" }
                                option { value: "pdf", "→ PDF" }
                                option { value: "docx", "→ DOCX" }
                                option { value: "txt", "→ TXT" }
                                option { value: "md", "→ Markdown" }
                                option { value: "html", "→ HTML" }
                                option { value: "pptx", "→ PPTX" }
                                option { value: "xlsx", "→ XLSX" }
                                option { value: "csv", "→ CSV" }
                                option { value: "json", "→ JSON" }
                                option { value: "mp3", "→ MP3" }
                                option { value: "wav", "→ WAV" }
                                option { value: "mp4", "→ MP4" }
                                option { value: "png", "→ PNG" }
                                option { value: "jpg", "→ JPG" }
                                option { value: "zip", "→ ZIP" }
                            }
                            button {
                                class: "btn-secondary fs-btn",
                                r#type: "button",
                                disabled: shelf_count == 0 || ui_now.shelf_busy,
                                title: "Convert shelf files with the Converter pipeline",
                                onclick: move |_| shelf_convert.call(()),
                                Icon { kind: IconKind::Convert, size: 14 }
                                span { if ui_now.shelf_busy { "Working…" } else { "Convert" } }
                            }
                            button {
                                class: "btn-primary fs-btn",
                                r#type: "button",
                                disabled: shelf_count == 0 || ui_now.transfer_busy,
                                title: "Share shelf files over Wi-Fi Transfer (QR / PIN)",
                                onclick: move |_| shelf_transfer.call(()),
                                Icon { kind: IconKind::Share, size: 14 }
                                span { if ui_now.transfer_busy { "Preparing…" } else { "Transfer" } }
                            }
                        }
                    }
                    if !ui_now.shelf_convert_results.is_empty() {
                        div { class: "fs-shelf-results",
                            for item in ui_now.shelf_convert_results.iter() {
                                {
                                    let cls = if item.success {
                                        "fs-shelf-result ok"
                                    } else {
                                        "fs-shelf-result err"
                                    };
                                    let text = if item.success {
                                        format!(
                                            "{} → {}",
                                            item.name,
                                            item.filename
                                                .clone()
                                                .unwrap_or_else(|| "converted".to_string())
                                        )
                                    } else {
                                        format!(
                                            "{}: {}",
                                            item.name,
                                            item.error
                                                .clone()
                                                .unwrap_or_else(|| "failed".to_string())
                                        )
                                    };
                                    rsx! {
                                        span { key: "{item.source}", class: "{cls}", "{text}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Dedicated hidden upload input used by the `+` -> "Add files" action.
            input {
                id: "fs-add-files-input",
                class: "sr-only",
                r#type: "file",
                multiple: true,
                tabindex: "-1",
                aria_hidden: "true",
                onchange: move |ev| {
                    let files: Vec<FileData> = ev.files();
                    if files.is_empty() {
                        return;
                    }
                    let api = api.clone();
                    let mut toast = toast;
                    spawn(async move {
                        let mut payload = Vec::with_capacity(files.len());
                        for f in files {
                            if let Ok(bytes) = f.read_bytes().await {
                                payload.push((f.name(), bytes.to_vec()));
                            }
                        }
                        let _ = document::eval(
                            "var el=document.getElementById('fs-add-files-input');if(el)el.value='';",
                        );
                        if payload.is_empty() {
                            toast.error("Could not read selected files");
                            return;
                        }
                        let count = payload.len();
                        match api.upload_media_files(payload).await {
                            Ok(_) => {
                                toast.success(format!(
                                    "Added {count} file{} to Uploads",
                                    if count == 1 { "" } else { "s" }
                                ));
                                let uploads_path = state
                                    .read()
                                    .roots
                                    .iter()
                                    .find(|r| r.id == "workspace:uploads")
                                    .map(|r| r.path.clone());
                                if let Some(path) = uploads_path {
                                    navigate_active.call(path);
                                } else {
                                    let (ti, pi) = active_indices(state);
                                    refresh_pane(state, api.clone(), ti, pi);
                                }
                            }
                            Err(err) => toast.error(format!("Add files failed: {err}")),
                        }
                    });
                },
            }

            // Hidden back-navigation intercept button (triggered by Android <| or top-left <)
            button {
                id: "fs-back-intercept-btn",
                r#type: "button",
                style: "display:none;",
                aria_hidden: "true",
                onclick: move |_| {
                    if plus_menu_open() {
                        plus_menu_open.set(false);
                    } else if mobile_tools_open() {
                        mobile_tools_open.set(false);
                    } else if mobile_search_open() {
                        mobile_search_open.set(false);
                    } else if state.read().quick_look.is_some() {
                        state.write().quick_look = None;
                    } else if docs_view_open() {
                        if docs_select_mode() {
                            docs_select_mode.set(false);
                            docs_selected.write().clear();
                        } else {
                            docs_view_open.set(false);
                            nav_back_home.replace(crate::app::Route::Home {});
                        }
                    } else if state.read().shelf_open {
                        state.write().shelf_open = false;
                    } else if state.read().jobs_drawer_open {
                        state.write().jobs_drawer_open = false;
                    } else if state
                        .read()
                        .active_pane()
                        .is_some_and(|p| p.history_idx > 0)
                    {
                        go_history_pane(state, api_back_btn.clone(), active_tab_idx, active_pane_idx, -1);
                    } else {
                        nav_back_home.replace(crate::app::Route::Home {});
                    }
                },
            }

            // ---- Mobile Tools Bottom Sheet (4 collapsible categories; never shifts list) ----
            if mobile_tools_open() {
                div {
                    class: "fs-mobile-sheet-backdrop",
                    onclick: move |_| mobile_tools_open.set(false),
                    div {
                        class: "fs-mobile-sheet",
                        onclick: move |e: MouseEvent| e.stop_propagation(),
                        div { class: "fs-ms-handle" }
                        div { class: "fs-ms-head",
                            strong { "Tools & Options" }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                aria_label: "Close tools",
                                onclick: move |_| mobile_tools_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }

                        // Category 1: Create & Organize
                        div { class: "fs-ms-cat",
                            button {
                                class: "fs-ms-cat-btn",
                                r#type: "button",
                                onclick: move |_| {
                                    let next = if mobile_tools_cat() == "create" { "" } else { "create" };
                                    mobile_tools_cat.set(next.to_string());
                                },
                                span { class: "fs-ms-cat-label",
                                    Icon { kind: IconKind::Folder, size: 16 }
                                    "Create & Organize"
                                }
                                Icon {
                                    kind: if mobile_tools_cat() == "create" { IconKind::ChevronDown } else { IconKind::ChevronRight },
                                    size: 16
                                }
                            }
                            if mobile_tools_cat() == "create" {
                                div { class: "fs-ms-sub",
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            open_new_folder.call(());
                                        },
                                        Icon { kind: IconKind::Plus, size: 15 }
                                        span { "New Folder" }
                                    }
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            toggle_shelf.call(());
                                        },
                                        Icon { kind: IconKind::Archive, size: 15 }
                                        span {
                                            if shelf_count > 0 { "File Shelf ({shelf_count})" } else { "File Shelf" }
                                        }
                                    }
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            toggle_jobs.call(());
                                        },
                                        Icon { kind: IconKind::Jobs, size: 15 }
                                        span {
                                            if jobs_active_now > 0 { "Jobs ({jobs_active_now} active)" } else { "Background Jobs" }
                                        }
                                    }
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        disabled: !journal_now.can_undo,
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            do_undo.call(());
                                        },
                                        Icon { kind: IconKind::ChevronLeft, size: 15 }
                                        span { "Undo" }
                                    }
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        disabled: !journal_now.can_redo,
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            do_redo.call(());
                                        },
                                        Icon { kind: IconKind::ChevronRight, size: 15 }
                                        span { "Redo" }
                                    }
                                    Link {
                                        class: "fs-ms-item",
                                        to: crate::app::Route::Trash {},
                                        onclick: move |_| mobile_tools_open.set(false),
                                        Icon { kind: IconKind::Trash, size: 15 }
                                        span { "Trash / Recycle Bin" }
                                    }
                                }
                            }
                        }

                        // Category 2: Storage & Path
                        div { class: "fs-ms-cat",
                            button {
                                class: "fs-ms-cat-btn",
                                r#type: "button",
                                onclick: move |_| {
                                    let next = if mobile_tools_cat() == "storage" { "" } else { "storage" };
                                    mobile_tools_cat.set(next.to_string());
                                },
                                span { class: "fs-ms-cat-label",
                                    Icon { kind: IconKind::Server, size: 16 }
                                    "Storage & Path"
                                }
                                Icon {
                                    kind: if mobile_tools_cat() == "storage" { IconKind::ChevronDown } else { IconKind::ChevronRight },
                                    size: 16
                                }
                            }
                            if mobile_tools_cat() == "storage" {
                                div { class: "fs-ms-sub",
                                    for root in drives.iter() {
                                        {
                                            let rpath = root.path.clone();
                                            let rname = root.name.clone();
                                            let is_cur = active_path == rpath;
                                            rsx! {
                                                button {
                                                    key: "ms-drv-{rpath}",
                                                    class: if is_cur { "fs-ms-item active" } else { "fs-ms-item" },
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        mobile_tools_open.set(false);
                                                        navigate_active.call(rpath.clone());
                                                    },
                                                    Icon { kind: IconKind::Server, size: 15 }
                                                    span { "{rname}" }
                                                }
                                            }
                                        }
                                    }
                                    for root in workspace_roots.iter() {
                                        {
                                            let rpath = root.path.clone();
                                            let rname = root.name.clone();
                                            let is_cur = active_path == rpath;
                                            rsx! {
                                                button {
                                                    key: "ms-ws-{rpath}",
                                                    class: if is_cur { "fs-ms-item active" } else { "fs-ms-item" },
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        mobile_tools_open.set(false);
                                                        navigate_active.call(rpath.clone());
                                                    },
                                                    Icon { kind: IconKind::Folder, size: 15 }
                                                    span { "{rname}" }
                                                }
                                            }
                                        }
                                    }
                                    button {
                                        class: if address_bar_open() { "fs-ms-item active" } else { "fs-ms-item" },
                                        r#type: "button",
                                        onclick: move |_| {
                                            address_bar_open.set(!address_bar_open());
                                            mobile_tools_open.set(false);
                                        },
                                        Icon { kind: IconKind::Edit, size: 15 }
                                        span {
                                            if address_bar_open() { "Hide Path Bar" } else { "Edit Path" }
                                        }
                                    }
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            refresh_pane(state, api_ms_refresh.clone(), active_tab_idx, active_pane_idx);
                                        },
                                        Icon { kind: IconKind::Refresh, size: 15 }
                                        span { "Refresh" }
                                    }
                                }
                            }
                        }

                        // Category 3: View & Options
                        div { class: "fs-ms-cat",
                            button {
                                class: "fs-ms-cat-btn",
                                r#type: "button",
                                onclick: move |_| {
                                    let next = if mobile_tools_cat() == "view" { "" } else { "view" };
                                    mobile_tools_cat.set(next.to_string());
                                },
                                span { class: "fs-ms-cat-label",
                                    Icon { kind: IconKind::Grid, size: 16 }
                                    "View & Options"
                                }
                                Icon {
                                    kind: if mobile_tools_cat() == "view" { IconKind::ChevronDown } else { IconKind::ChevronRight },
                                    size: 16
                                }
                            }
                            if mobile_tools_cat() == "view" {
                                div { class: "fs-ms-sub",
                                    for (label, mode) in [
                                        ("Details (Name + Size)", ViewMode::Details),
                                        ("Compact List", ViewMode::List),
                                        ("Icons Grid", ViewMode::Icons),
                                        ("Photos Grid", ViewMode::Photos),
                                    ] {
                                        {
                                            let is_cur = active_view_mode == mode;
                                            rsx! {
                                                button {
                                                    key: "ms-vm-{label}",
                                                    class: if is_cur { "fs-ms-item active" } else { "fs-ms-item" },
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        set_pane_view(state, active_tab_idx, active_pane_idx, mode);
                                                        mobile_tools_open.set(false);
                                                    },
                                                    Icon { kind: if is_cur { IconKind::Check } else { IconKind::Grid }, size: 15 }
                                                    span { "{label}" }
                                                }
                                            }
                                        }
                                    }
                                    button {
                                        class: if active_hidden { "fs-ms-item active" } else { "fs-ms-item" },
                                        r#type: "button",
                                        onclick: move |_| {
                                            toggle_pane_hidden(state, api_ms_hidden.clone(), active_tab_idx, active_pane_idx);
                                            mobile_tools_open.set(false);
                                        },
                                        Icon { kind: IconKind::Eye, size: 15 }
                                        span {
                                            if active_hidden { "Hide Hidden Files" } else { "Show Hidden Files" }
                                        }
                                    }
                                }
                            }
                        }

                        // Category 4: Folders & Tabs
                        div { class: "fs-ms-cat",
                            button {
                                class: "fs-ms-cat-btn",
                                r#type: "button",
                                onclick: move |_| {
                                    let next = if mobile_tools_cat() == "tabs" { "" } else { "tabs" };
                                    mobile_tools_cat.set(next.to_string());
                                },
                                span { class: "fs-ms-cat-label",
                                    Icon { kind: IconKind::Layers, size: 16 }
                                    "Quick Folders & Tabs"
                                }
                                Icon {
                                    kind: if mobile_tools_cat() == "tabs" { IconKind::ChevronDown } else { IconKind::ChevronRight },
                                    size: 16
                                }
                            }
                            if mobile_tools_cat() == "tabs" {
                                div { class: "fs-ms-sub",
                                    button {
                                        class: if mobile_search_open() { "fs-ms-item active" } else { "fs-ms-item" },
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_search_open.set(!mobile_search_open());
                                            mobile_tools_open.set(false);
                                        },
                                        Icon { kind: IconKind::Search, size: 15 }
                                        span {
                                            if mobile_search_open() { "Hide Folder Search" } else { "Search This Folder" }
                                        }
                                    }
                                    for root in user_roots.iter() {
                                        {
                                            let rpath = root.path.clone();
                                            let rname = root.name.clone();
                                            rsx! {
                                                button {
                                                    key: "ms-usr-{rpath}",
                                                    class: "fs-ms-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        mobile_tools_open.set(false);
                                                        navigate_active.call(rpath.clone());
                                                    },
                                                    Icon { kind: IconKind::Folder, size: 15 }
                                                    span { "{rname}" }
                                                }
                                            }
                                        }
                                    }
                                    button {
                                        class: "fs-ms-item",
                                        r#type: "button",
                                        onclick: move |_| {
                                            mobile_tools_open.set(false);
                                            new_tab(state, api_ms_tab.clone(), None);
                                        },
                                        Icon { kind: IconKind::Plus, size: 15 }
                                        span { "New Tab" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ---- Background Jobs drawer ----
            if jobs_drawer_open_now {
                FsJobsDrawer {
                    jobs: jobs_now.clone(),
                    active_count: jobs_active_now,
                    on_close: move |_| {
                        state.write().jobs_drawer_open = false;
                    },
                    on_pause: move |id: String| job_pause.call(id),
                    on_resume: move |id: String| job_resume.call(id),
                    on_cancel: move |id: String| job_cancel.call(id),
                    on_resolve: move |args: (String, String, bool)| job_resolve.call(args),
                }
            }

            // ---- New Folder / Rename / Delete modal ----
            if let Some(modal_kind) = ui_now.modal.clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| {
                        if !ui.peek().modal_busy {
                            ui.write().modal = None;
                        }
                    },
                    div {
                        class: "modal-dialog fs-modal",
                        onclick: move |e| e.stop_propagation(),
                        onkeydown: move |e: KeyboardEvent| {
                            e.stop_propagation();
                            if e.key() == Key::Escape && !ui.peek().modal_busy {
                                ui.write().modal = None;
                            }
                        },
                        div { class: "modal-header",
                            h3 {
                                { match &modal_kind {
                                    ModalKind::NewFolder => "New Folder",
                                    ModalKind::Rename { .. } => "Rename",
                                    ModalKind::Delete { permanent: true, .. } => "Delete Permanently",
                                    ModalKind::Delete { .. } => "Move to Recycle Bin",
                                } }
                            }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                disabled: ui_now.modal_busy,
                                onclick: move |_| ui.write().modal = None,
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body",
                            { match &modal_kind {
                                ModalKind::NewFolder => rsx! {
                                    p { class: "fs-modal-hint", "Create a new folder inside the active directory." }
                                    input {
                                        class: "input fs-modal-input",
                                        r#type: "text",
                                        autofocus: true,
                                        placeholder: "Folder name",
                                        value: "{ui_now.modal_input}",
                                        oninput: move |e| ui.write().modal_input = e.value(),
                                        onkeydown: modal_keydown,
                                        onmounted: move |e| {
                                            spawn(async move {
                                                let _ = e.set_focus(true).await;
                                            });
                                        },
                                    }
                                },
                                ModalKind::Rename { current_name, .. } => rsx! {
                                    p { class: "fs-modal-hint", "Rename “{current_name}”." }
                                    input {
                                        class: "input fs-modal-input",
                                        r#type: "text",
                                        autofocus: true,
                                        value: "{ui_now.modal_input}",
                                        oninput: move |e| ui.write().modal_input = e.value(),
                                        onkeydown: modal_keydown,
                                        onmounted: move |e| {
                                            spawn(async move {
                                                let _ = e.set_focus(true).await;
                                            });
                                        },
                                    }
                                },
                                ModalKind::Delete { paths, permanent } => rsx! {
                                    p { class: "fs-modal-hint",
                                        if *permanent {
                                            "Permanently delete {paths.len()} item(s)? This cannot be undone."
                                        } else {
                                            "Move {paths.len()} item(s) to the Recycle Bin? You can undo this with Ctrl+Z."
                                        }
                                    }
                                    ul { class: "fs-modal-list",
                                        for p in paths.iter().take(8) {
                                            li { key: "{p}", "{p}" }
                                        }
                                        if paths.len() > 8 {
                                            li { "… and {paths.len() - 8} more" }
                                        }
                                    }
                                },
                            } }
                            if let Some(err) = ui_now.modal_error.clone() {
                                div { class: "fs-modal-error", "{err}" }
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "btn-secondary",
                                r#type: "button",
                                disabled: ui_now.modal_busy,
                                onclick: move |_| ui.write().modal = None,
                                "Cancel"
                            }
                            button {
                                class: if matches!(&modal_kind, ModalKind::Delete { .. }) { "btn-primary fs-danger-btn" } else { "btn-primary" },
                                r#type: "button",
                                disabled: ui_now.modal_busy,
                                onclick: move |_| submit_modal.call(()),
                                {
                                    match &modal_kind {
                                        ModalKind::NewFolder => "Create",
                                        ModalKind::Rename { .. } => "Rename",
                                        ModalKind::Delete { permanent: true, .. } => "Delete Permanently",
                                        ModalKind::Delete { .. } => "Move to Recycle Bin",
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ---- Batch Rename modal ----
            if let Some(batch) = ui_now.batch.clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| {
                        let busy = ui.peek().batch.as_ref().map(|b| b.busy).unwrap_or(false);
                        if !busy {
                            ui.write().batch = None;
                        }
                    },
                    div {
                        class: "modal-dialog fs-modal fs-batch-modal",
                        onclick: move |e| e.stop_propagation(),
                        onkeydown: move |e: KeyboardEvent| {
                            e.stop_propagation();
                            if e.key() == Key::Escape {
                                let busy = ui
                                    .peek()
                                    .batch
                                    .as_ref()
                                    .map(|b| b.busy)
                                    .unwrap_or(false);
                                if !busy {
                                    ui.write().batch = None;
                                }
                            }
                        },
                        div { class: "modal-header",
                            h3 { "Batch Rename" }
                            span { class: "fs-batch-count", "{batch.paths.len()} item(s)" }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                disabled: batch.busy,
                                onclick: move |_| ui.write().batch = None,
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body fs-batch-body",
                            div { class: "fs-batch-form",
                                div { class: "fs-batch-field fs-batch-field-wide",
                                    label { "Pattern" }
                                    input {
                                        class: "input",
                                        r#type: "text",
                                        spellcheck: "false",
                                        autocomplete: "off",
                                        placeholder: "{pattern_hint}",
                                        value: "{batch.pattern}",
                                        oninput: move |e| {
                                            let val = e.value();
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.pattern = val;
                                            }
                                            preview_now.call(());
                                        },
                                    }
                                    div { class: "fs-batch-chips",
                                        button {
                                            class: "fs-chip",
                                            r#type: "button",
                                            title: "Original file name without extension",
                                            onclick: move |_| append_template.call("{name}"),
                                            "{chip_name}"
                                        }
                                        button {
                                            class: "fs-chip",
                                            r#type: "button",
                                            title: "Sequential number",
                                            onclick: move |_| append_template.call("{n}"),
                                            "{chip_n}"
                                        }
                                        button {
                                            class: "fs-chip",
                                            r#type: "button",
                                            title: "Zero-padded sequential number (3 digits)",
                                            onclick: move |_| append_template.call("{n:03}"),
                                            "{chip_n3}"
                                        }
                                        button {
                                            class: "fs-chip",
                                            r#type: "button",
                                            title: "Date (YYYY-MM-DD)",
                                            onclick: move |_| append_template.call("{date}"),
                                            "{chip_date}"
                                        }
                                        button {
                                            class: "fs-chip",
                                            r#type: "button",
                                            title: "File extension (without dot)",
                                            onclick: move |_| append_template.call("{ext}"),
                                            "{chip_ext}"
                                        }
                                    }
                                }
                                div { class: "fs-batch-field",
                                    label { "Find" }
                                    input {
                                        class: "input",
                                        r#type: "text",
                                        spellcheck: "false",
                                        autocomplete: "off",
                                        placeholder: "Text or regex to find",
                                        value: "{batch.find}",
                                        oninput: move |e| {
                                            let val = e.value();
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.find = val;
                                            }
                                            preview_now.call(());
                                        },
                                    }
                                }
                                div { class: "fs-batch-field",
                                    label { "Replace with" }
                                    input {
                                        class: "input",
                                        r#type: "text",
                                        spellcheck: "false",
                                        autocomplete: "off",
                                        placeholder: "Replacement",
                                        value: "{batch.replace}",
                                        oninput: move |e| {
                                            let val = e.value();
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.replace = val;
                                            }
                                            preview_now.call(());
                                        },
                                    }
                                }
                                div { class: "fs-batch-field",
                                    label { "Case" }
                                    select {
                                        class: "input",
                                        value: "{batch.case}",
                                        onchange: move |e| {
                                            let val = e.value();
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.case = val;
                                            }
                                            preview_now.call(());
                                        },
                                        option { value: "none", "No change" }
                                        option { value: "lower", "lowercase" }
                                        option { value: "upper", "UPPERCASE" }
                                        option { value: "title", "Title Case" }
                                    }
                                }
                                div { class: "fs-batch-field fs-batch-inline",
                                    label { class: "fs-batch-check",
                                        input {
                                            r#type: "checkbox",
                                            checked: batch.use_regex,
                                            onchange: move |e| {
                                                let val = e.checked();
                                                if let Some(b) = ui.write().batch.as_mut() {
                                                    b.use_regex = val;
                                                }
                                                preview_now.call(());
                                            },
                                        }
                                        span { "Use regular expression" }
                                    }
                                }
                                div { class: "fs-batch-field fs-batch-num",
                                    label { "Start" }
                                    input {
                                        class: "input",
                                        r#type: "number",
                                        value: "{batch.start}",
                                        oninput: move |e| {
                                            let val = e.value().parse::<i64>().unwrap_or(1);
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.start = val;
                                            }
                                            preview_now.call(());
                                        },
                                    }
                                }
                                div { class: "fs-batch-field fs-batch-num",
                                    label { "Step" }
                                    input {
                                        class: "input",
                                        r#type: "number",
                                        value: "{batch.step}",
                                        oninput: move |e| {
                                            let val = e.value().parse::<i64>().unwrap_or(1);
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.step = val;
                                            }
                                            preview_now.call(());
                                        },
                                    }
                                }
                                div { class: "fs-batch-field",
                                    label { "Date (YYYY-MM-DD, blank = today)" }
                                    input {
                                        class: "input",
                                        r#type: "date",
                                        value: "{batch.date}",
                                        oninput: move |e| {
                                            let val = e.value();
                                            if let Some(b) = ui.write().batch.as_mut() {
                                                b.date = val;
                                            }
                                            preview_now.call(());
                                        },
                                    }
                                }
                            }
                            div { class: "fs-batch-status",
                                if batch.previewing {
                                    span { class: "fs-batch-previewing", "Updating preview…" }
                                } else if let Some(err) = batch.preview_error.clone() {
                                    span { class: "fs-batch-err", "{err}" }
                                } else if let Some(preview) = batch.preview.clone() {
                                    span { class: "fs-batch-summary",
                                        "{preview.changed_count} will be renamed · {preview.error_count} error(s)"
                                    }
                                } else {
                                    span { class: "fs-batch-previewing", "Preview will appear here…" }
                                }
                            }
                            if let Some(preview) = batch.preview.clone() {
                                div { class: "fs-batch-preview",
                                    for item in preview.items.iter().take(250) {
                                        {
                                            let row_cls = if item.error.is_some() {
                                                "fs-batch-row err"
                                            } else if item.changed {
                                                "fs-batch-row changed"
                                            } else {
                                                "fs-batch-row"
                                            };
                                            rsx! {
                                                div { key: "{item.path}", class: "{row_cls}",
                                                    span { class: "fs-batch-old", title: "{item.old_name}", "{item.old_name}" }
                                                    span { class: "fs-batch-arrow", "→" }
                                                    span { class: "fs-batch-new", title: "{item.new_name}", "{item.new_name}" }
                                                    if let Some(err) = item.error.clone() {
                                                        span { class: "fs-batch-err", "{err}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if preview.items.len() > 250 {
                                        div { class: "fs-batch-more",
                                            "… and {preview.items.len() - 250} more item(s)"
                                        }
                                    }
                                }
                            }
                            if let Some(err) = batch.error.clone() {
                                div { class: "fs-modal-error", "{err}" }
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "btn-secondary",
                                r#type: "button",
                                disabled: batch.busy,
                                onclick: move |_| ui.write().batch = None,
                                "Cancel"
                            }
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                disabled: batch.busy || batch.previewing || !batch.preview.as_ref().map(|p| p.can_apply).unwrap_or(false),
                                onclick: move |_| apply_batch.call(()),
                                if batch.busy { "Renaming…" } else { "Apply Rename" }
                            }
                        }
                    }
                }
            }

            // ---- Wi-Fi Transfer modal (File Shelf) ----
            if let Some(sess) = ui_now.transfer.clone() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| {
                        if !ui.peek().transfer_busy {
                            ui.write().transfer = None;
                        }
                    },
                    div {
                        class: "modal-dialog fs-modal fs-transfer-modal",
                        onclick: move |e| e.stop_propagation(),
                        onkeydown: move |e: KeyboardEvent| {
                            e.stop_propagation();
                            if e.key() == Key::Escape && !ui.peek().transfer_busy {
                                ui.write().transfer = None;
                            }
                        },
                        div { class: "modal-header",
                            h3 { "Quick Share over Wi-Fi" }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                disabled: ui_now.transfer_busy,
                                onclick: move |_| ui.write().transfer = None,
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "modal-body fs-transfer-body",
                            div { class: "party-qr-box fs-transfer-qr", dangerous_inner_html: "{sess.qr_svg}" }
                            div { class: "fs-transfer-info",
                                div { class: "fs-transfer-row",
                                    span { class: "fs-transfer-label", "PIN" }
                                    span { class: "fs-transfer-pin", "{sess.pin}" }
                                }
                                div { class: "fs-transfer-row",
                                    span { class: "fs-transfer-label", "Join URL" }
                                    code { class: "fs-transfer-url", "{sess.join_url}" }
                                }
                                div { class: "fs-transfer-row",
                                    span { class: "fs-transfer-label", "Shared" }
                                    span { "{sess.staged.len()} file(s) · session {sess.session_id}" }
                                }
                                div { class: "fs-transfer-row",
                                    span { class: "fs-transfer-label", "Expires" }
                                    span { "in {sess.expires_in_sec}s" }
                                }
                            }
                            p { class: "fs-modal-hint",
                                "Scan the QR code or open the join URL on another device on the same network and enter the PIN."
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "btn-secondary",
                                r#type: "button",
                                disabled: ui_now.transfer_busy,
                                onclick: move |_| ui.write().transfer = None,
                                "Close"
                            }
                            button {
                                class: "btn-primary fs-danger-btn",
                                r#type: "button",
                                disabled: ui_now.transfer_busy,
                                onclick: move |_| stop_transfer.call(()),
                                if ui_now.transfer_busy { "Stopping…" } else { "Stop Sharing" }
                            }
                        }
                    }
                }
            }

            // ---- Dedicated Documents Category View (mobile File Explorer style) ----
            if docs_view_open() {
                {
                    let active_ext = docs_ext_filter();
                    let q_doc = docs_search_q().trim().to_lowercase();
                    let sort_mode = docs_sort_mode();
                    let cur_view = docs_view_mode();
                    let is_grid = cur_view == "grid";
                    let is_waterfall = cur_view == "waterfall";
                    let mut filtered_docs: Vec<FsEntry> = docs_items
                        .read()
                        .iter()
                        .filter(|e| {
                            let ext = e
                                .name
                                .rsplit('.')
                                .next()
                                .unwrap_or("")
                                .to_lowercase();
                            let ext_ok = match active_ext.as_str() {
                                "pdf" => ext == "pdf",
                                "doc" => matches!(ext.as_str(), "doc" | "docx" | "rtf" | "odt"),
                                "xls" => matches!(ext.as_str(), "xls" | "xlsx" | "csv" | "ods"),
                                "ppt" => matches!(ext.as_str(), "ppt" | "pptx" | "odp" | "pps" | "ppsx" | "pptm"),
                                "txt" => matches!(ext.as_str(), "txt" | "md" | "log" | "json"),
                                _ => true,
                            };
                            ext_ok && (q_doc.is_empty() || e.name.to_lowercase().contains(&q_doc))
                        })
                        .cloned()
                        .collect();
                    match sort_mode.as_str() {
                        "date_asc" => filtered_docs.sort_by(|a, b| a.modified_ms.cmp(&b.modified_ms)),
                        "name_asc" => filtered_docs.sort_by(|a, b| crate::pages::media_helpers::natural_cmp(&a.name, &b.name)),
                        "size_desc" => filtered_docs.sort_by(|a, b| b.size.cmp(&a.size)),
                        _ => filtered_docs.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms)),
                    }
                    let total_docs = filtered_docs.len();
                    let now_ms = {
                        #[cfg(target_arch = "wasm32")]
                        {
                            js_sys::Date::now() as u64
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0)
                        }
                    };
                    let mut grouped_docs: Vec<(String, Vec<FsEntry>)> = Vec::new();
                    for entry in filtered_docs {
                        let label = format_doc_date_group(entry.modified_ms, now_ms);
                        if let Some((last_l, ref mut vec)) = grouped_docs.last_mut() {
                            if *last_l == label {
                                vec.push(entry);
                                continue;
                            }
                        }
                        grouped_docs.push((label, vec![entry]));
                    }
                    let api_docs_refresh = api.clone();
                    let nav_docs_back = use_navigator();
                    rsx! {
                        div {
                            class: "docs-overlay",
                            div { class: if docs_select_mode() { "docs-topbar is-selecting" } else { "docs-topbar" },
                                if docs_select_mode() {
                                    button {
                                        class: "trash-pill-btn",
                                        r#type: "button",
                                        onclick: move |_| {
                                            docs_select_mode.set(false);
                                            docs_selected.write().clear();
                                        },
                                        "Cancel"
                                    }
                                    span { class: "trash-sel-count",
                                        {
                                            let sc = docs_selected.read().len();
                                            if sc == 1 { "1 selected".to_string() } else { format!("{sc} selected") }
                                        }
                                    }
                                    button {
                                        class: "trash-pill-btn",
                                        r#type: "button",
                                        onclick: {
                                            let all_doc_paths: Vec<String> = docs_items.read().iter().map(|e| e.path.clone()).collect();
                                            move |_| {
                                                let cur_len = docs_selected.read().len();
                                                let mut s = docs_selected.write();
                                                if !all_doc_paths.is_empty() && cur_len == all_doc_paths.len() {
                                                    s.clear();
                                                } else {
                                                    s.clear();
                                                    for p in &all_doc_paths {
                                                        s.insert(p.clone());
                                                    }
                                                }
                                            }
                                        },
                                        if !docs_items.read().is_empty() && docs_selected.read().len() == docs_items.read().len() {
                                            "Clear"
                                        } else {
                                            "Select all"
                                        }
                                    }
                                } else {
                                button {
                                    class: "docs-circle-btn",
                                    r#type: "button",
                                    aria_label: "Back",
                                    onclick: move |_| {
                                        docs_view_open.set(false);
                                        nav_docs_back.replace(crate::app::Route::Home {});
                                    },
                                    Icon { kind: IconKind::ChevronLeft, size: 20 }
                                }
                                div { class: "docs-title-block",
                                    h2 { class: "docs-title", "Documents" }
                                    span { class: "docs-subtitle", "{total_docs} items in total" }
                                }
                                div { class: "docs-topbar-actions",
                                    div { class: "docs-menu-anchor",
                                        button {
                                            class: if docs_view_menu_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                                            r#type: "button",
                                            aria_label: "View options",
                                            onclick: move |_| {
                                                let next = !docs_view_menu_open();
                                                docs_view_menu_open.set(next);
                                                docs_more_menu_open.set(false);
                                            },
                                            Icon { kind: if is_grid { IconKind::Grid } else { IconKind::List }, size: 18 }
                                        }
                                        if docs_view_menu_open() {
                                            div { class: "docs-glass-menu",
                                                button {
                                                    class: "docs-glass-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        docs_view_mode.set("grid".to_string());
                                                        docs_view_menu_open.set(false);
                                                    },
                                                    span { "Grid view" }
                                                    if is_grid { Icon { kind: IconKind::Check, size: 16 } }
                                                }
                                                button {
                                                    class: "docs-glass-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        docs_view_mode.set("waterfall".to_string());
                                                        docs_view_menu_open.set(false);
                                                    },
                                                    span { "Waterfall" }
                                                    if is_waterfall { Icon { kind: IconKind::Check, size: 16 } }
                                                }
                                                button {
                                                    class: "docs-glass-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        docs_view_mode.set("list".to_string());
                                                        docs_view_menu_open.set(false);
                                                    },
                                                    span { "List view" }
                                                    if !is_grid && !is_waterfall { Icon { kind: IconKind::Check, size: 16 } }
                                                }
                                            }
                                        }
                                    }
                                    button {
                                        class: if docs_search_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                                        r#type: "button",
                                        aria_label: "Search documents",
                                        onclick: move |_| {
                                            docs_search_open.set(!docs_search_open());
                                            docs_view_menu_open.set(false);
                                            docs_more_menu_open.set(false);
                                        },
                                        Icon { kind: IconKind::Search, size: 18 }
                                    }
                                    div { class: "docs-menu-anchor",
                                        button {
                                            class: if docs_more_menu_open() { "docs-circle-btn active" } else { "docs-circle-btn" },
                                            r#type: "button",
                                            aria_label: "Sort and more options",
                                            onclick: move |_| {
                                                let next = !docs_more_menu_open();
                                                docs_more_menu_open.set(next);
                                                docs_view_menu_open.set(false);
                                            },
                                            Icon { kind: IconKind::Sliders, size: 17 }
                                        }
                                        if docs_more_menu_open() {
                                            div { class: "docs-glass-menu",
                                                div { class: "docs-glass-label", "Sort" }
                                                for (sid, slabel) in [
                                                    ("date_desc", "Date (newest first)"),
                                                    ("date_asc", "Date (oldest first)"),
                                                    ("name_asc", "Name (A–Z)"),
                                                    ("size_desc", "Size (largest first)"),
                                                ] {
                                                    button {
                                                        key: "docsort-{sid}",
                                                        class: "docs-glass-item",
                                                        r#type: "button",
                                                        onclick: move |_| {
                                                            docs_sort_mode.set(sid.to_string());
                                                            docs_more_menu_open.set(false);
                                                        },
                                                        span { "{slabel}" }
                                                        if sort_mode == sid { Icon { kind: IconKind::Check, size: 16 } }
                                                    }
                                                }
                                                div { class: "docs-glass-sep" }
                                                button {
                                                    class: "docs-glass-item",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        docs_more_menu_open.set(false);
                                                        let api_c = api_docs_refresh.clone();
                                                        let mut docs_cache_c = docs_cache;
                                                        docs_loading.set(true);
                                                        docs_error.set(None);
                                                        spawn(async move {
                                                            let (scan_root, conv_root) = match api_c.fs_roots().await {
                                                                Ok(r) => {
                                                                    let primary = r
                                                                        .roots
                                                                        .iter()
                                                                        .find(|rt| rt.id == "drive:internal" || rt.path == "/storage/emulated/0" || rt.path == "/sdcard")
                                                                        .or_else(|| r.roots.iter().find(|rt| rt.kind == "drive" && !rt.path.trim().is_empty()))
                                                                        .map(|rt| rt.path.clone())
                                                                        .filter(|p| !p.trim().is_empty())
                                                                        .or_else(|| (!r.home.trim().is_empty()).then_some(r.home.clone()))
                                                                        .or_else(|| (!r.default_path.trim().is_empty()).then_some(r.default_path.clone()));
                                                                    let conv = r
                                                                        .roots
                                                                        .iter()
                                                                        .find(|rt| rt.id == "workspace:converted" && !rt.path.trim().is_empty())
                                                                        .map(|rt| rt.path.clone());
                                                                    (primary, conv)
                                                                }
                                                                Err(_) => (None, None),
                                                            };
                                                            match api_c.fs_search("type:document", scan_root.as_deref(), 3000, false).await {
                                                                Ok(r) => {
                                                                    let mut entries = r.entries;
                                                                    entries.retain(|e| !e.is_dir);
                                                                    let mut seen: std::collections::HashSet<String> =
                                                                        entries.iter().map(|e| e.path.to_lowercase()).collect();
                                                                    if let Ok(ppt_res) = api_c
                                                                        .fs_search("ext:ppt ext:pptx ext:odp ext:pps ext:ppsx ext:pptm", scan_root.as_deref(), 500, false)
                                                                        .await
                                                                    {
                                                                        for e in ppt_res.entries {
                                                                            if !e.is_dir && seen.insert(e.path.to_lowercase()) {
                                                                                entries.push(e);
                                                                            }
                                                                        }
                                                                    }
                                                                    if let Some(cr) = conv_root.as_deref() {
                                                                        if let Ok(cr_res) = api_c.fs_search("type:document", Some(cr), 300, false).await {
                                                                            for e in cr_res.entries {
                                                                                if !e.is_dir && seen.insert(e.path.to_lowercase()) {
                                                                                    entries.push(e);
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                    entries.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
                                                                    docs_items.set(entries.clone());
                                                                    docs_cache_c.cache.set(crate::app::DocsCache {
                                                                        items: entries,
                                                                        loaded: true,
                                                                    });
                                                                }
                                                                Err(err) => docs_error.set(Some(err)),
                                                            }
                                                            docs_loading.set(false);
                                                        });
                                                    },
                                                    span { "Refresh" }
                                                    Icon { kind: IconKind::Refresh, size: 15 }
                                                }
                                            }
                                        }
                                    }
                                }
                                }
                            }

                            div { class: "docs-chips",
                                for (cid, clabel, cls) in [
                                    ("all", "All", "all"),
                                    ("pdf", "PDF", "pdf"),
                                    ("doc", "DOC", "doc"),
                                    ("xls", "XLS", "xls"),
                                    ("ppt", "PPT", "ppt"),
                                    ("txt", "TXT", "txt"),
                                ] {
                                    button {
                                        key: "docchip-{cid}",
                                        class: if active_ext == cid { "docs-chip active" } else { "docs-chip" },
                                        r#type: "button",
                                        onclick: move |_| docs_ext_filter.set(cid.to_string()),
                                        span { class: "docs-chip-dot is-{cls}" }
                                        span { "{clabel}" }
                                    }
                                }
                            }

                            if docs_search_open() {
                                div { class: "docs-search-wrap",
                                    Icon { kind: IconKind::Search, size: 16 }
                                    input {
                                        class: "docs-search-input",
                                        r#type: "search",
                                        placeholder: "Search documents…",
                                        value: "{docs_search_q}",
                                        oninput: move |e| docs_search_q.set(e.value()),
                                    }
                                }
                            }

                            div { class: "docs-body",
                                if docs_loading() {
                                    div { class: "docs-empty",
                                        crate::components::dot_loader::DotLoader { size: 58, label: "Loading documents…".to_string() }
                                    }
                                } else if let Some(err) = docs_error() {
                                    div { class: "docs-empty",
                                        p { style: "color: #f87171;", "{err}" }
                                    }
                                } else if grouped_docs.is_empty() {
                                    div { class: "docs-empty",
                                        Icon { kind: IconKind::File, size: 36 }
                                        p { "No documents found." }
                                    }
                                } else {
                                    for (group_label, entries) in grouped_docs {
                                        section {
                                            key: "docgrp-{group_label}",
                                            class: "docs-group",
                                            h3 { class: "docs-group-header", "{group_label}" }
                                            div { class: if is_grid { "docs-items-grid" } else if is_waterfall { "docs-items-waterfall" } else { "docs-items-list" },
                                                for entry in entries {
                                                    {
                                                        let ext_raw = entry.name.rsplit('.').next().unwrap_or("FILE").to_lowercase();
                                                        let badge_cls = doc_badge_class(&ext_raw);
                                                        let badge_txt = doc_badge_label(&ext_raw);
                                                        let size_txt = format_doc_size(entry.size);
                                                        let date_txt = format_doc_short_date(entry.modified_ms);
                                                        let entry_open = entry.clone();
                                                        let doc_path_sel = entry.path.clone();
                                                        let doc_path_ctx = entry.path.clone();
                                                        let is_doc_sel = docs_selected.read().contains(&entry.path);
                                                        let is_docs_sel_mode = docs_select_mode();
                                                        rsx! {
                                                            button {
                                                                key: "docrow-{entry.path}",
                                                                class: if is_grid || is_waterfall {
                                                                    if is_doc_sel { "docs-card is-selected" } else { "docs-card" }
                                                                } else if is_doc_sel {
                                                                    "docs-row is-selected"
                                                                } else {
                                                                    "docs-row"
                                                                },
                                                                r#type: "button",
                                                                oncontextmenu: move |e| {
                                                                    e.prevent_default();
                                                                    docs_select_mode.set(true);
                                                                    docs_selected.write().insert(doc_path_ctx.clone());
                                                                },
                                                                onclick: move |_| {
                                                                    if docs_select_mode() {
                                                                        let mut s = docs_selected.write();
                                                                        if !s.remove(&doc_path_sel) {
                                                                            s.insert(doc_path_sel.clone());
                                                                        }
                                                                        return;
                                                                    }
                                                                    state.write().quick_look = Some(entry_open.clone());
                                                                },
                                                                div { class: "docs-badge is-{badge_cls}",
                                                                    "{badge_txt}"
                                                                    if ext_raw == "pdf" {
                                                                        img {
                                                                            class: "docs-thumb-img",
                                                                            src: "{api.fs_pdf_page_url(&entry.path, 1, 0.45)}",
                                                                            alt: "",
                                                                            loading: "lazy",
                                                                            decoding: "async",
                                                                        }
                                                                    } else if matches!(ext_raw.as_str(), "docx" | "pptx" | "txt" | "md" | "markdown" | "rtf") {
                                                                        img {
                                                                            class: "docs-thumb-img",
                                                                            src: "{api.fs_thumbnail_url(&entry.path, 128, 2)}",
                                                                            alt: "",
                                                                            loading: "lazy",
                                                                            decoding: "async",
                                                                        }
                                                                    }
                                                                }
                                                                div { class: "docs-row-meta",
                                                                    span { class: "docs-row-name", "{entry.name}" }
                                                                    span { class: "docs-row-sub", "{size_txt} | {date_txt}" }
                                                                }
                                                                if is_docs_sel_mode {
                                                                    span {
                                                                        class: if is_doc_sel { "fs-row-check is-checked" } else { "fs-row-check" },
                                                                        if is_doc_sel {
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
                        if docs_select_mode() && !docs_selected.read().is_empty() {
                            div { class: "trash-float-wrap",
                                div { class: "trash-float-pill",
                                    button {
                                        class: "trash-float-btn is-danger",
                                        r#type: "button",
                                        onclick: move |_| docs_confirm_delete.set(true),
                                        Icon { kind: IconKind::Trash, size: 20 }
                                        span { "Delete ({docs_selected.read().len()})" }
                                    }
                                }
                            }
                        }
                        if docs_confirm_delete() {
                            div {
                                class: "fma-del-backdrop",
                                role: "dialog",
                                aria_modal: "true",
                                onclick: move |_| docs_confirm_delete.set(false),
                                div {
                                    class: "fma-del-sheet",
                                    onclick: move |e| e.stop_propagation(),
                                    h3 { class: "fma-del-title",
                                        "Delete {docs_selected.read().len()} document(s)?"
                                    }
                                    p { class: "fma-del-body",
                                        "Selected documents will be moved to \"Trash\", where you can restore them anytime or permanently delete them."
                                    }
                                    div { class: "fma-del-actions",
                                        button {
                                            class: "fma-del-btn is-cancel",
                                            r#type: "button",
                                            onclick: move |_| docs_confirm_delete.set(false),
                                            "Cancel"
                                        }
                                        button {
                                            class: "fma-del-btn is-delete",
                                            r#type: "button",
                                            onclick: {
                                                let api_del = api.clone();
                                                move |_| {
                                                    docs_confirm_delete.set(false);
                                                    let sel: Vec<String> = docs_selected.read().iter().cloned().collect();
                                                    let api_del = api_del.clone();
                                                    spawn(async move {
                                                        match api_del.fs_delete(&sel, true).await {
                                                            Ok(_) => {
                                                                docs_items.write().retain(|e| !sel.contains(&e.path));
                                                                docs_selected.write().clear();
                                                                docs_select_mode.set(false);
                                                            }
                                                            Err(err) => toast.error(format!("Could not move to Trash: {err}")),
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
                    }
                }
            }

            // ---- Quick Look overlay ----
            if let Some(entry) = quick_look_now {
                FsQuickLook {
                    key: "{entry.path}",
                    entry: entry.clone(),
                    on_close: move |_| state.write().quick_look = None,
                    on_open: move |entry: FsEntry| {
                        state.write().quick_look = None;
                        if entry.is_dir {
                            let (ti, pi) = active_indices(state);
                            navigate_pane(state, api_open_q.clone(), ti, pi, entry.path, true);
                        }
                    },
                }
            }
        }
    }
}

// Keep unused imports referenced if features are trimmed later.
#[allow(dead_code)]
fn _unused_refs() {}

fn doc_badge_class(ext: &str) -> &'static str {
    match ext {
        "pdf" => "pdf",
        "doc" | "docx" | "rtf" | "odt" => "doc",
        "xls" | "xlsx" | "csv" | "ods" => "xls",
        "ppt" | "pptx" | "odp" | "pps" | "ppsx" | "pptm" => "ppt",
        _ => "txt",
    }
}

fn doc_badge_label(ext: &str) -> &'static str {
    match ext {
        "pdf" => "PDF",
        "doc" | "docx" => "DOC",
        "xls" | "xlsx" => "XLS",
        "csv" => "CSV",
        "ppt" | "pptx" | "pps" | "ppsx" | "pptm" => "PPT",
        "txt" => "TXT",
        "md" => "MD",
        _ => "FILE",
    }
}

fn format_doc_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

fn format_doc_date_group(modified_ms: u64, now_ms: u64) -> String {
    if modified_ms == 0 {
        return "Earlier".to_string();
    }
    let day = (modified_ms / 86_400_000) as i64;
    let today = (now_ms / 86_400_000) as i64;
    let diff = today.saturating_sub(day);
    if diff <= 0 {
        "Today".to_string()
    } else if diff == 1 {
        "Yesterday".to_string()
    } else if diff <= 6 {
        format!("{diff} days ago")
    } else {
        let (y, m, d) = civil_from_days(day);
        format!("{y}/{m:02}/{d:02}")
    }
}

fn format_doc_short_date(modified_ms: u64) -> String {
    if modified_ms == 0 {
        return "—".to_string();
    }
    let day = (modified_ms / 86_400_000) as i64;
    let (_, m, d) = civil_from_days(day);
    let month = match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    };
    format!("{d} {month}")
}
