use dioxus::prelude::*;

use crate::api::types::PerformanceSnapshot;
use crate::api::{use_api_client, ApiClient};
use crate::components::icons::{Icon, IconKind};

const HISTORY_LEN: usize = 40;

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
    } else if bytes < 1024u64 * 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else {
        format!(
            "{:.2} TB",
            bytes as f64 / (1024.0 * 1024.0 * 1024.0 * 1024.0)
        )
    }
}

fn fmt_rate(bytes_per_sec: u64) -> String {
    format!("{}/s", fmt_bytes(bytes_per_sec))
}

fn fmt_remaining(sec: u64) -> String {
    let hours = sec / 3600;
    let minutes = (sec % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m remaining")
    } else {
        format!("{minutes}m remaining")
    }
}

fn sparkline_points(values: &[f64], fixed_max: Option<f64>, width: f64, height: f64) -> String {
    if values.len() < 2 {
        return format!("0,{:.1} {:.1},{:.1}", height - 2.0, width, height - 2.0);
    }
    let max = fixed_max
        .unwrap_or_else(|| values.iter().cloned().fold(0.0_f64, f64::max))
        .max(1.0);
    let step = width / (values.len() - 1) as f64;
    let mut out = String::new();
    for (idx, value) in values.iter().enumerate() {
        let norm = (value / max).clamp(0.0, 1.0);
        let x = idx as f64 * step;
        let y = height - norm * (height - 4.0) - 2.0;
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{x:.1},{y:.1}"));
    }
    out
}

fn push_hist(sig: &mut Signal<Vec<f64>>, value: f64) {
    let mut hist = sig.write();
    hist.push(value);
    if hist.len() > HISTORY_LEN {
        let excess = hist.len() - HISTORY_LEN;
        hist.drain(0..excess);
    }
}

async fn fetch_snapshot(
    api: ApiClient,
    mut snapshot: Signal<Option<PerformanceSnapshot>>,
    mut error_msg: Signal<Option<String>>,
    mut cpu_hist: Signal<Vec<f64>>,
    mut mem_hist: Signal<Vec<f64>>,
    mut rx_hist: Signal<Vec<f64>>,
    mut tx_hist: Signal<Vec<f64>>,
    mut refreshing: Signal<bool>,
) {
    refreshing.set(true);
    match api.performance_snapshot().await {
        Ok(snap) => {
            push_hist(&mut cpu_hist, snap.cpu.usage_percent);
            push_hist(&mut mem_hist, snap.memory.usage_percent);
            push_hist(&mut rx_hist, snap.network.rx_bytes_per_sec as f64);
            push_hist(&mut tx_hist, snap.network.tx_bytes_per_sec as f64);
            snapshot.set(Some(snap));
            error_msg.set(None);
        }
        Err(err) => {
            error_msg.set(Some(err));
        }
    }
    refreshing.set(false);
}

#[component]
pub fn Performance() -> Element {
    let api = use_api_client();
    let snapshot = use_signal(|| Option::<PerformanceSnapshot>::None);
    let error_msg = use_signal(|| Option::<String>::None);
    let cpu_hist = use_signal(Vec::<f64>::new);
    let mem_hist = use_signal(Vec::<f64>::new);
    let rx_hist = use_signal(Vec::<f64>::new);
    let tx_hist = use_signal(Vec::<f64>::new);
    let mut paused = use_signal(|| false);
    let refreshing = use_signal(|| false);
    let mut initialized = use_signal(|| false);

    let api_loop = api.clone();
    use_effect(move || {
        if initialized() {
            return;
        }
        initialized.set(true);
        let api = api_loop.clone();
        spawn(async move {
            loop {
                if !paused() {
                    fetch_snapshot(
                        api.clone(),
                        snapshot,
                        error_msg,
                        cpu_hist,
                        mem_hist,
                        rx_hist,
                        tx_hist,
                        refreshing,
                    )
                    .await;
                }
                let _ = document::eval("new Promise(r => setTimeout(r, 2000))").await;
            }
        });
    });

    let snap_opt = snapshot();
    let err_now = error_msg();
    let paused_now = paused();
    let refreshing_now = refreshing();
    let cpu_history = cpu_hist();
    let mem_history = mem_hist();
    let rx_history = rx_hist();
    let tx_history = tx_hist();

    let api_refresh = api.clone();
    let on_refresh = move |_| {
        let api = api_refresh.clone();
        spawn(async move {
            fetch_snapshot(
                api,
                snapshot,
                error_msg,
                cpu_hist,
                mem_hist,
                rx_hist,
                tx_hist,
                refreshing,
            )
            .await;
        });
    };

    rsx! {
        section { class: "performance-page",
            div { class: "page-header-bar cleaner-header",
                div { class: "page-header-left",
                    h1 { "Performance" }
                    p { "Live CPU, memory, disk, network, battery and thermal metrics - sampled on this device, never uploaded." }
                }
                div { class: "workspace-hero-actions",
                    button {
                        class: "btn-secondary performance-pause-btn",
                        r#type: "button",
                        onclick: move |_| paused.set(!paused_now),
                        Icon { kind: if paused_now { IconKind::Play } else { IconKind::Pause }, size: 15 }
                        span { if paused_now { "Resume" } else { "Pause" } }
                    }
                    button {
                        class: "btn-primary performance-refresh-btn",
                        r#type: "button",
                        disabled: refreshing_now,
                        onclick: on_refresh,
                        Icon { kind: IconKind::Refresh, size: 15 }
                        span { if refreshing_now { "Sampling." } else { "Refresh" } }
                    }
                }
            }

            if let Some(ref sc) = snap_opt {
                div { class: "performance-status-strip",
                    div { class: "performance-status-left",
                        span { class: "performance-platform-badge", "{sc.platform}" }
                        span {
                            class: if paused_now { "performance-live-dot is-paused" } else { "performance-live-dot" },
                        }
                        span { class: "performance-status-text",
                            if paused_now { "Paused - refresh to take a new sample" } else { "Live - refreshes every 2 seconds" }
                        }
                    }
                    span { class: "performance-status-meta",
                        "Sample {sc.sample_ms} ms - {sc.cpu.logical_cores} logical cores"
                    }
                }
            }

            if let Some(ref err) = err_now {
                div { class: "cleaner-notice",
                    Icon { kind: IconKind::Alert, size: 15 }
                    span { "Could not read performance metrics: {err}" }
                }
            }

            if snap_opt.is_none() && refreshing_now {
                div { class: "empty-panel", style: "margin: 24px 0;",
                    p { "Collecting the first sample." }
                }
            } else if let Some(ref sc) = snap_opt {
                if !sc.supported && !sc.message.is_empty() {
                    div { class: "cleaner-notice",
                        Icon { kind: IconKind::Alert, size: 15 }
                        span { "{sc.message}" }
                    }
                }

                {
                let cpu_pct = sc.cpu.usage_percent.clamp(0.0, 100.0);
                let mem_pct = sc.memory.usage_percent.clamp(0.0, 100.0);
                let cpu_bar_style = format!("width: {:.1}%;", cpu_pct);
                let mem_bar_style = format!("width: {:.1}%;", mem_pct);
                let cpu_points = sparkline_points(&cpu_history, Some(100.0), 120.0, 40.0);
                let mem_points = sparkline_points(&mem_history, Some(100.0), 120.0, 40.0);
                let rx_points = sparkline_points(&rx_history, None, 120.0, 40.0);
                let tx_points = sparkline_points(&tx_history, None, 120.0, 40.0);

                rsx! {
                div { class: "performance-primary-grid",
                    div { class: "performance-card performance-cpu-card",
                        div { class: "performance-card-head",
                            span { class: "performance-card-label", "CPU" }
                            span { class: "performance-card-icon", Icon { kind: IconKind::Speedometer, size: 16 } }
                        }
                        div { class: "performance-card-value-row",
                            strong { class: "performance-card-value", "{cpu_pct:.1}%" }
                            span { class: "performance-card-sub", "{sc.cpu.logical_cores} logical cores" }
                        }
                        div { class: "performance-spark-wrap",
                            svg {
                                class: "performance-sparkline",
                                view_box: "0 0 120 40",
                                preserve_aspect_ratio: "none",
                                polyline {
                                    points: "{cpu_points}",
                                    fill: "none",
                                    stroke: "currentColor",
                                    stroke_width: "2",
                                    vector_effect: "non-scaling-stroke",
                                    stroke_linecap: "round",
                                    stroke_linejoin: "round",
                                }
                            }
                        }
                        div { class: "cleaner-bar-track",
                            div { class: "cleaner-bar-fill", style: "{cpu_bar_style}" }
                        }
                        span { class: "performance-card-foot",
                            "Total system utilization across all cores"
                        }
                    }

                    div { class: "performance-card performance-memory-card",
                        div { class: "performance-card-head",
                            span { class: "performance-card-label", "Memory" }
                            span { class: "performance-card-icon", Icon { kind: IconKind::Server, size: 16 } }
                        }
                        div { class: "performance-card-value-row",
                            strong { class: "performance-card-value", "{fmt_bytes(sc.memory.used_bytes)}" }
                            span { class: "performance-card-sub", "of {fmt_bytes(sc.memory.total_bytes)}" }
                        }
                        div { class: "performance-spark-wrap",
                            svg {
                                class: "performance-sparkline is-memory",
                                view_box: "0 0 120 40",
                                preserve_aspect_ratio: "none",
                                polyline {
                                    points: "{mem_points}",
                                    fill: "none",
                                    stroke: "currentColor",
                                    stroke_width: "2",
                                    vector_effect: "non-scaling-stroke",
                                    stroke_linecap: "round",
                                    stroke_linejoin: "round",
                                }
                            }
                        }
                        div { class: "cleaner-bar-track",
                            div { class: "cleaner-bar-fill is-memory", style: "{mem_bar_style}" }
                        }
                        span { class: "performance-card-foot",
                            "{mem_pct:.1}% used - {fmt_bytes(sc.memory.available_bytes)} available"
                        }
                    }
                }

                div { class: "performance-grid",
                    div { class: "performance-card performance-network-card",
                        div { class: "performance-card-head",
                            span { class: "performance-card-label", "Network" }
                            span { class: "performance-card-icon", Icon { kind: IconKind::ArrowUpRight, size: 16 } }
                        }
                        if !sc.network.available {
                            p { class: "performance-empty-note", "Network counters are unavailable on this platform." }
                        } else {
                            div { class: "performance-net-grid",
                                div { class: "performance-net-stat",
                                    span { class: "performance-net-label", "Download" }
                                    strong { class: "performance-net-value", "{fmt_rate(sc.network.rx_bytes_per_sec)}" }
                                    svg {
                                        class: "performance-sparkline is-net",
                                        view_box: "0 0 120 40",
                                        preserve_aspect_ratio: "none",
                                        polyline {
                                            points: "{rx_points}",
                                            fill: "none",
                                            stroke: "currentColor",
                                            stroke_width: "2",
                                            vector_effect: "non-scaling-stroke",
                                            stroke_linecap: "round",
                                            stroke_linejoin: "round",
                                        }
                                    }
                                }
                                div { class: "performance-net-stat is-upload",
                                    span { class: "performance-net-label", "Upload" }
                                    strong { class: "performance-net-value", "{fmt_rate(sc.network.tx_bytes_per_sec)}" }
                                    svg {
                                        class: "performance-sparkline is-net is-upload",
                                        view_box: "0 0 120 40",
                                        preserve_aspect_ratio: "none",
                                        polyline {
                                            points: "{tx_points}",
                                            fill: "none",
                                            stroke: "currentColor",
                                            stroke_width: "2",
                                            vector_effect: "non-scaling-stroke",
                                            stroke_linecap: "round",
                                            stroke_linejoin: "round",
                                        }
                                    }
                                }
                            }
                            span { class: "performance-card-foot",
                                "Session total - {fmt_bytes(sc.network.total_rx_bytes)} received / {fmt_bytes(sc.network.total_tx_bytes)} sent"
                            }
                        }
                    }

                    div { class: "performance-card performance-power-card",
                        div { class: "performance-card-head",
                            span { class: "performance-card-label", "Battery & Thermal" }
                            span { class: "performance-card-icon", Icon { kind: IconKind::Layers, size: 16 } }
                        }
                        if let Some(ref bat) = sc.battery {
                            if bat.present {
                                {
                                let pct_val = bat.percent.map(|p| p.min(100)).unwrap_or(0);
                                let pct_style = format!("width: {pct_val}%;");
                                let pct_label = bat
                                    .percent
                                    .map(|p| format!("{p}%"))
                                    .unwrap_or_else(|| "-".to_string());
                                let state_label = if bat.charging {
                                    "Charging"
                                } else if bat.plugged_in {
                                    "Plugged in"
                                } else {
                                    "On battery"
                                };
                                rsx! {
                                div { class: "performance-battery-row",
                                    strong { class: "performance-card-value", "{pct_label}" }
                                    div { class: "performance-battery-info",
                                        span { class: "performance-battery-state", "{state_label}" }
                                        if let Some(sec) = bat.time_remaining_sec {
                                            span { class: "performance-card-sub", "{fmt_remaining(sec)}" }
                                        }
                                    }
                                }
                                div { class: "cleaner-bar-track",
                                    div { class: "cleaner-bar-fill is-battery", style: "{pct_style}" }
                                }
                                }
                                }
                            } else {
                                p { class: "performance-empty-note", "No battery detected." }
                            }
                        } else {
                            div { class: "performance-battery-empty",
                                strong { class: "performance-card-value", "AC" }
                                span { class: "performance-card-sub", "No battery detected on this device" }
                            }
                        }
                        div { class: "performance-thermal-row",
                            span { class: "performance-thermal-label", "Temperature" }
                            if let Some(temp) = sc.temperature_c {
                                strong { class: "performance-thermal-value", "{temp:.1} °C" }
                            } else {
                                span { class: "performance-thermal-missing",
                                    if sc.platform == "windows" {
                                        "Not exposed by Windows without vendor sensor tools"
                                    } else {
                                        "No readable thermal zone"
                                    }
                                }
                            }
                        }
                    }
                }

                div { class: "performance-card performance-disks-card",
                    div { class: "performance-card-head",
                        span { class: "performance-card-label", "Drives" }
                        span { class: "performance-status-meta", "{sc.disks.len()} fixed volumes" }
                    }
                    if sc.disks.is_empty() {
                        p { class: "performance-empty-note", "No fixed disks reported." }
                    } else {
                        div { class: "performance-disk-list",
                            for disk in sc.disks.iter() {
                                {
                                    let pct = disk.usage_percent.clamp(0.0, 100.0);
                                    let style = format!("width: {:.1}%;", pct);
                                    rsx! {
                                        div { key: "{disk.mount}", class: "performance-disk-row",
                                            div { class: "performance-disk-head",
                                                div { class: "performance-disk-title",
                                                    Icon { kind: IconKind::Folder, size: 15 }
                                                    span { class: "performance-disk-label", "{disk.label}" }
                                                    span { class: "performance-disk-mount", "{disk.mount}" }
                                                }
                                                span { class: "performance-disk-size",
                                                    "{fmt_bytes(disk.used_bytes)} / {fmt_bytes(disk.total_bytes)}"
                                                }
                                            }
                                            div { class: "cleaner-bar-track",
                                                div { class: "cleaner-bar-fill", style: "{style}" }
                                            }
                                            div { class: "performance-disk-foot",
                                                span { "{pct:.1}% used" }
                                                span { "{fmt_bytes(disk.free_bytes)} free" }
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
            } else if err_now.is_none() {
                div { class: "empty-panel", style: "margin: 24px 0;",
                    p { "Waiting for the first performance sample." }
                }
            }
        }
    }
}
