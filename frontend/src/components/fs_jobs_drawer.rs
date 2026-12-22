//! Background File Operations job queue drawer (Phase B).
//!
//! Shows live progress for copy/move/delete jobs with pause/resume/cancel controls and an inline
//! conflict dialog (`Replace`, `Skip`, `Keep Both`, `Apply to all`).

use dioxus::prelude::*;

use crate::api::types::FsJob;
use crate::components::icons::{Icon, IconKind};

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

fn format_speed(bps: f64) -> String {
    if bps <= 0.0 {
        "—".to_string()
    } else {
        format!("{}/s", format_bytes(bps.max(1.0) as u64))
    }
}

fn format_eta(sec: u64) -> String {
    if sec == 0 {
        "—".to_string()
    } else if sec < 60 {
        format!("{sec}s")
    } else if sec < 3600 {
        format!("{}m {:02}s", sec / 60, sec % 60)
    } else {
        format!("{}h {:02}m", sec / 3600, (sec % 3600) / 60)
    }
}

fn base_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "copy" => "Copy",
        "move" => "Move",
        "delete" => "Delete",
        _ => "Job",
    }
}

fn kind_icon(kind: &str) -> IconKind {
    match kind {
        "copy" => IconKind::Layers,
        "move" => IconKind::ArrowUpRight,
        "delete" => IconKind::Trash,
        _ => IconKind::File,
    }
}

fn status_label(status: &str) -> &'static str {
    match status {
        "queued" => "Queued",
        "running" => "Running",
        "paused" => "Paused",
        "awaiting_conflict" => "Needs attention",
        "completed" => "Completed",
        "cancelled" => "Cancelled",
        "failed" => "Failed",
        _ => "Job",
    }
}

fn source_summary(job: &FsJob) -> String {
    let first = job
        .sources
        .first()
        .map(|s| base_name(s))
        .unwrap_or_else(|| "items".to_string());
    if job.sources.len() > 1 {
        format!("{first} + {} more", job.sources.len() - 1)
    } else {
        first
    }
}

#[component]
pub fn FsJobsDrawer(
    jobs: Vec<FsJob>,
    active_count: usize,
    on_close: EventHandler<()>,
    on_pause: EventHandler<String>,
    on_resume: EventHandler<String>,
    on_cancel: EventHandler<String>,
    on_resolve: EventHandler<(String, String, bool)>,
) -> Element {
    let mut apply_all = use_signal(|| false);

    rsx! {
        aside { class: "fs-jobs-drawer", aria_label: "Background jobs",
            onkeydown: move |e: KeyboardEvent| e.stop_propagation(),
            div { class: "fs-drawer-head",
                div { class: "fs-drawer-title",
                    Icon { kind: IconKind::Layers, size: 16 }
                    span { "Background Jobs" }
                    if active_count > 0 {
                        span { class: "fs-badge active", "{active_count} active" }
                    }
                }
                button {
                    class: "icon-button sm",
                    r#type: "button",
                    title: "Close jobs drawer",
                    onclick: move |_| on_close.call(()),
                    Icon { kind: IconKind::Close, size: 16 }
                }
            }
            div { class: "fs-drawer-body",
                if jobs.is_empty() {
                    div { class: "fs-drawer-empty",
                        Icon { kind: IconKind::Layers, size: 28 }
                        p { "No background jobs yet." }
                        p { class: "fs-empty-hint",
                            "Copy, move or delete items to follow progress, pause/resume, or resolve conflicts here."
                        }
                    }
                } else {
                    for job in jobs.iter() {
                        {
                            let job = job.clone();
                            let id = job.id.clone();
                            let status = job.status.clone();
                            let active = job.active;
                            let finished = matches!(status.as_str(), "completed" | "cancelled" | "failed");
                            let paused = status == "paused";
                            let pct = job.percent.clamp(0.0, 100.0);
                            let pct_label = format!("{pct:.1}");
                            let bar_style = format!("width: {pct:.1}%;");
                            let summary = source_summary(&job);
                            let icon = kind_icon(&job.kind);
                            let klabel = kind_label(&job.kind);
                            let slabel = status_label(&job.status);
                            let status_cls = format!("fs-job-status {}", status);
                            let size_txt = if job.total_bytes > 0 {
                                format!("{} / {}", format_bytes(job.done_bytes), format_bytes(job.total_bytes))
                            } else {
                                format!("{} / {} items", job.done_items, job.total_items)
                            };
                            let item_txt = if job.total_items > 0 {
                                format!("{}/{} items", job.done_items, job.total_items)
                            } else {
                                String::new()
                            };
                            let speed_txt = format_speed(job.speed_bps);
                            let eta_txt = format_eta(job.eta_sec);
                            let show_speed = matches!(status.as_str(), "running" | "paused" | "awaiting_conflict") && job.total_bytes > 0;
                            let current_line = job.current_items.first().cloned().unwrap_or_default();
                            let dest_line = job.dest.clone().unwrap_or_default();
                            let id_pause = id.clone();
                            let id_resume = id.clone();
                            let id_cancel = id.clone();
                            let error_txt = job.error.clone().unwrap_or_default();
                            let conflict = job.pending_conflict.clone();
                            let sources_title = job.sources.join(", ");
                            rsx! {
                                div { key: "{job.id}", class: if active { "fs-job-card active" } else { "fs-job-card" },
                                    div { class: "fs-job-top",
                                        span { class: "fs-job-kind",
                                            Icon { kind: icon, size: 14 }
                                            "{klabel}"
                                        }
                                        span { class: "{status_cls}", "{slabel}" }
                                        span { class: "fs-job-spacer" }
                                        if !finished {
                                            if paused {
                                                button {
                                                    class: "icon-button sm",
                                                    r#type: "button",
                                                    title: "Resume job",
                                                    onclick: move |_| on_resume.call(id_resume.clone()),
                                                    Icon { kind: IconKind::Play, size: 14 }
                                                }
                                            } else if status != "awaiting_conflict" {
                                                button {
                                                    class: "icon-button sm",
                                                    r#type: "button",
                                                    title: "Pause job",
                                                    onclick: move |_| on_pause.call(id_pause.clone()),
                                                    Icon { kind: IconKind::Pause, size: 14 }
                                                }
                                            }
                                            button {
                                                class: "icon-button sm",
                                                r#type: "button",
                                                title: "Cancel job",
                                                onclick: move |_| on_cancel.call(id_cancel.clone()),
                                                Icon { kind: IconKind::Close, size: 14 }
                                            }
                                        }
                                    }
                                    div { class: "fs-job-name", title: "{sources_title}", "{summary}" }
                                    if !dest_line.is_empty() {
                                        div { class: "fs-job-dest", title: "{dest_line}", "→ {dest_line}" }
                                    }
                                    div { class: "fs-progress",
                                        div { class: "fs-progress-fill", style: "{bar_style}" }
                                    }
                                    div { class: "fs-job-meta",
                                        span { "{size_txt}" }
                                        span { "{pct_label}%" }
                                        if !item_txt.is_empty() {
                                            span { "{item_txt}" }
                                        }
                                        if job.skipped > 0 {
                                            span { "{job.skipped} skipped" }
                                        }
                                        if show_speed {
                                            span { "{speed_txt} · ETA {eta_txt}" }
                                        }
                                    }
                                    if !current_line.is_empty() && status == "running" {
                                        div { class: "fs-job-current", "Copying {current_line}" }
                                    }
                                    if !error_txt.is_empty() {
                                        div { class: "fs-job-error", "{error_txt}" }
                                    }
                                    if let Some(c) = conflict {
                                        {
                                            let cname = c.name.clone();
                                            let cdest = c.dest.clone();
                                            let csource = c.source.clone();
                                            let csize = format_bytes(c.size);
                                            let cid_replace = id.clone();
                                            let cid_skip = id.clone();
                                            let cid_keep = id.clone();
                                            let cid_cancel = id.clone();
                                            rsx! {
                                                div { class: "fs-conflict-box",
                                                    div { class: "fs-conflict-title",
                                                        Icon { kind: IconKind::Alert, size: 14 }
                                                        span { "“{cname}” already exists in the destination" }
                                                    }
                                                    div { class: "fs-conflict-meta", title: "{csource} → {cdest}",
                                                        "{csource} → {cdest} · {csize}"
                                                    }
                                                    label { class: "fs-conflict-all",
                                                        input {
                                                            r#type: "checkbox",
                                                            checked: apply_all(),
                                                            onchange: move |e| apply_all.set(e.checked()),
                                                        }
                                                        span { "Apply to all remaining conflicts in this job" }
                                                    }
                                                    div { class: "fs-conflict-actions",
                                                        button {
                                                            class: "btn-secondary fs-btn",
                                                            r#type: "button",
                                                            title: "Overwrite the existing item",
                                                            onclick: move |_| on_resolve.call((cid_replace.clone(), "replace".to_string(), apply_all())),
                                                            "Replace"
                                                        }
                                                        button {
                                                            class: "btn-secondary fs-btn",
                                                            r#type: "button",
                                                            title: "Keep the existing item and skip this one",
                                                            onclick: move |_| on_resolve.call((cid_skip.clone(), "skip".to_string(), apply_all())),
                                                            "Skip"
                                                        }
                                                        button {
                                                            class: "btn-primary fs-btn",
                                                            r#type: "button",
                                                            title: "Keep both copies by renaming the incoming item",
                                                            onclick: move |_| on_resolve.call((cid_keep.clone(), "keep_both".to_string(), apply_all())),
                                                            "Keep Both"
                                                        }
                                                        button {
                                                            class: "fs-link-btn fs-conflict-cancel",
                                                            r#type: "button",
                                                            onclick: move |_| on_resolve.call((cid_cancel.clone(), "cancel".to_string(), false)),
                                                            "Cancel job"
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
