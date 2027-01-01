//! Pure helper functions extracted from `files.rs` (Slice 3 modularization).

use dioxus::html::FileData;
use dioxus::prelude::*;

use crate::api::types::{FsBatchRenameRequest, FsJob, FsRoot, FsShelfTransferResponse};
use crate::api::ApiClient;
use crate::components::fs_pane::{format_bytes, ExplorerState, UiState};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::ToastState;
use crate::path_display::friendly_storage_path;

pub(super) fn active_indices(state: Signal<ExplorerState>) -> (usize, usize) {
    let st = state.read();
    let ti = st.active_tab;
    let pi = st.tabs.get(ti).map(|t| t.active_pane).unwrap_or(0);
    (ti, pi)
}

pub(super) fn active_pane_selection(state: Signal<ExplorerState>) -> (Vec<String>, String) {
    let st = state.read();
    match st.active_pane() {
        Some(p) => (p.selected_paths(), p.path.clone()),
        None => (Vec::new(), String::new()),
    }
}

/// Creates a LAN transfer session and uploads browser/OS-dropped files into it.
pub(super) async fn quick_share_upload_files(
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

pub(super) fn upsert_job(mut state: Signal<ExplorerState>, job: FsJob) {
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
pub(super) fn submit_job(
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

pub(super) fn run_batch_preview(mut ui: Signal<UiState>, api: ApiClient) {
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

pub(super) fn root_item(root: &FsRoot, active: bool, navigate_to: Callback<String>) -> Element {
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


pub(super) fn _unused_refs() {}

pub(super) fn doc_badge_class(ext: &str) -> &'static str {
    match ext {
        "pdf" => "pdf",
        "doc" | "docx" | "rtf" | "odt" => "doc",
        "xls" | "xlsx" | "csv" | "ods" => "xls",
        "ppt" | "pptx" | "odp" | "pps" | "ppsx" | "pptm" => "ppt",
        _ => "txt",
    }
}

pub(super) fn doc_badge_label(ext: &str) -> &'static str {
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

pub(super) fn format_doc_size(bytes: u64) -> String {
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

pub(super) fn civil_from_days(z: i64) -> (i64, u32, u32) {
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

pub(super) fn format_doc_date_group(modified_ms: u64, now_ms: u64) -> String {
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

pub(super) fn format_doc_short_date(modified_ms: u64) -> String {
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
