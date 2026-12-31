use dioxus::prelude::*;

use crate::api::types::{
    PerformanceLockEntry, PerformanceLocksResponse, PerformancePortEntry, PerformancePortsResponse,
    PerformanceSnapshot, PerformanceStartupEntry, PerformanceStartupResponse,
};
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

// ---------------------------------------------------------------------------
// Overview (snapshot) fetch
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Ports fetch
// ---------------------------------------------------------------------------

async fn fetch_ports(
    api: ApiClient,
    mut ports: Signal<Option<PerformancePortsResponse>>,
    mut error_msg: Signal<Option<String>>,
    mut refreshing: Signal<bool>,
) {
    refreshing.set(true);
    match api.performance_ports().await {
        Ok(data) => {
            ports.set(Some(data));
            error_msg.set(None);
        }
        Err(err) => {
            error_msg.set(Some(err));
        }
    }
    refreshing.set(false);
}

// ---------------------------------------------------------------------------
// File locks fetch
// ---------------------------------------------------------------------------

async fn fetch_locks(
    api: ApiClient,
    path: String,
    mut locks: Signal<Option<PerformanceLocksResponse>>,
    mut error_msg: Signal<Option<String>>,
    mut refreshing: Signal<bool>,
) {
    if path.trim().is_empty() {
        return;
    }
    refreshing.set(true);
    match api.performance_locks(&path).await {
        Ok(data) => {
            locks.set(Some(data));
            error_msg.set(None);
        }
        Err(err) => {
            error_msg.set(Some(err));
        }
    }
    refreshing.set(false);
}

// ---------------------------------------------------------------------------
// Startup fetch
// ---------------------------------------------------------------------------

async fn fetch_startup(
    api: ApiClient,
    mut startup: Signal<Option<PerformanceStartupResponse>>,
    mut error_msg: Signal<Option<String>>,
    mut refreshing: Signal<bool>,
) {
    refreshing.set(true);
    match api.performance_startup().await {
        Ok(data) => {
            startup.set(Some(data));
            error_msg.set(None);
        }
        Err(err) => {
            error_msg.set(Some(err));
        }
    }
    refreshing.set(false);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PerfTab {
    Overview,
    Ports,
    Locks,
    Startup,
}

impl PerfTab {}

#[component]
fn PerfTabButton(
    tab: PerfTab,
    label: &'static str,
    icon: IconKind,
    active: bool,
    on_tab: Callback<PerfTab>,
) -> Element {
    rsx! {
        button {
            class: if active { "performance-tab is-active" } else { "performance-tab" },
            r#type: "button",
            onclick: move |_| on_tab.call(tab),
            Icon { kind: icon, size: 14 }
            span { class: "performance-tab-label", "{label}" }
        }
    }
}

#[component]
pub fn Performance() -> Element {
    let api = use_api_client();

    // ---- Overview state ----
    let snapshot = use_signal(|| Option::<PerformanceSnapshot>::None);
    let snap_error = use_signal(|| Option::<String>::None);
    let cpu_hist = use_signal(Vec::<f64>::new);
    let mem_hist = use_signal(Vec::<f64>::new);
    let rx_hist = use_signal(Vec::<f64>::new);
    let tx_hist = use_signal(Vec::<f64>::new);
    let mut paused = use_signal(|| false);
    let refreshing = use_signal(|| false);
    let mut initialized = use_signal(|| false);

    // ---- Tab state ----
    let mut active_tab = use_signal(|| PerfTab::Overview);

    // ---- Ports state ----
    let ports_data = use_signal(|| Option::<PerformancePortsResponse>::None);
    let ports_error = use_signal(|| Option::<String>::None);
    let ports_refreshing = use_signal(|| false);
    let mut ports_loaded = use_signal(|| false);
    let mut ports_filter = use_signal(|| String::new());

    // ---- Locks state ----
    let mut locks_path = use_signal(|| String::new());
    let locks_data = use_signal(|| Option::<PerformanceLocksResponse>::None);
    let locks_error = use_signal(|| Option::<String>::None);
    let locks_refreshing = use_signal(|| false);
    let mut locks_filter = use_signal(|| String::new());

    // ---- Startup state ----
    let startup_data = use_signal(|| Option::<PerformanceStartupResponse>::None);
    let startup_error = use_signal(|| Option::<String>::None);
    let startup_refreshing = use_signal(|| false);
    let mut startup_loaded = use_signal(|| false);
    let mut startup_filter = use_signal(|| String::new());

    // ---- Overview polling loop ----
    {
        let api = api.clone();
        let snapshot = snapshot.clone();
        let snap_error = snap_error.clone();
        let cpu_hist = cpu_hist.clone();
        let mem_hist = mem_hist.clone();
        let rx_hist = rx_hist.clone();
        let tx_hist = tx_hist.clone();
        let refreshing = refreshing.clone();
        let paused = paused.clone();
        use_effect(move || {
            if initialized() {
                return;
            }
            initialized.set(true);
            let api = api.clone();
            spawn(async move {
                loop {
                    if !paused() {
                        fetch_snapshot(
                            api.clone(),
                            snapshot,
                            snap_error,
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
    }

    let on_refresh_overview = {
        let api = api.clone();
        let snapshot = snapshot.clone();
        let snap_error = snap_error.clone();
        let cpu_hist = cpu_hist.clone();
        let mem_hist = mem_hist.clone();
        let rx_hist = rx_hist.clone();
        let tx_hist = tx_hist.clone();
        let refreshing = refreshing.clone();
        move |_| {
            let api = api.clone();
            spawn(async move {
                fetch_snapshot(
                    api,
                    snapshot,
                    snap_error,
                    cpu_hist,
                    mem_hist,
                    rx_hist,
                    tx_hist,
                    refreshing,
                )
                .await;
            });
        }
    };

    // Keep a clone of api for the tab handlers (api is moved into on_tab).
    let api_for_tabs = api.clone();

    // ---- Tab click handlers ----
    let on_tab = move |tab: PerfTab| {
        active_tab.set(tab);
        match tab {
            PerfTab::Ports => {
                if !ports_loaded() {
                    ports_loaded.set(true);
                    let api = api_for_tabs.clone();
                    let ports_data = ports_data.clone();
                    let ports_error = ports_error.clone();
                    let ports_refreshing = ports_refreshing.clone();
                    spawn(async move {
                        fetch_ports(
                            api,
                            ports_data,
                            ports_error,
                            ports_refreshing,
                        )
                        .await;
                    });
                }
            }
            PerfTab::Startup => {
                if !startup_loaded() {
                    startup_loaded.set(true);
                    let api = api_for_tabs.clone();
                    let startup_data = startup_data.clone();
                    let startup_error = startup_error.clone();
                    let startup_refreshing = startup_refreshing.clone();
                    spawn(async move {
                        fetch_startup(
                            api,
                            startup_data,
                            startup_error,
                            startup_refreshing,
                        )
                        .await;
                    });
                }
            }
            PerfTab::Locks => {
                let path = locks_path();
                if !path.trim().is_empty() {
                    let api = api_for_tabs.clone();
                    let path = path.clone();
                    let locks_data = locks_data.clone();
                    let locks_error = locks_error.clone();
                    let locks_refreshing = locks_refreshing.clone();
                    spawn(async move {
                        fetch_locks(api, path, locks_data, locks_error, locks_refreshing).await;
                    });
                }
            }
            PerfTab::Overview => {}
        }
    };

    // Clone on_tab for each tab button (Callback is Clone; call needs &mut self).
    let mut on_tab_ports = on_tab.clone();
    let mut on_tab_startup = on_tab.clone();
    let mut on_tab_locks = on_tab.clone();
    let mut on_tab_overview = on_tab.clone();

    let on_refresh_ports = {
        let api = api.clone();
        let ports_data = ports_data.clone();
        let ports_error = ports_error.clone();
        let ports_refreshing = ports_refreshing.clone();
        move |_| {
            let api = api.clone();
            spawn(async move {
                fetch_ports(api, ports_data, ports_error, ports_refreshing).await;
            });
        }
    };

    let on_refresh_startup = {
        let api = api.clone();
        let startup_data = startup_data.clone();
        let startup_error = startup_error.clone();
        let startup_refreshing = startup_refreshing.clone();
        move |_| {
            let api = api.clone();
            spawn(async move {
                fetch_startup(api, startup_data, startup_error, startup_refreshing).await;
            });
        }
    };

    let on_check_locks = {
        let api = api.clone();
        let path = locks_path();
        let locks_data = locks_data.clone();
        let locks_error = locks_error.clone();
        let locks_refreshing = locks_refreshing.clone();
        move |_| {
            if path.trim().is_empty() {
                return;
            }
            let api = api.clone();
            let path = path.clone();
            spawn(async move {
                fetch_locks(api, path, locks_data, locks_error, locks_refreshing).await;
            });
        }
    };

    let on_locks_path_input = move |evt: FormEvent| {
        locks_path.set(evt.value());
    };

    let on_filter_ports = move |evt: FormEvent| {
        ports_filter.set(evt.value());
    };

    let on_filter_locks = move |evt: FormEvent| {
        locks_filter.set(evt.value());
    };

    let on_filter_startup = move |evt: FormEvent| {
        startup_filter.set(evt.value());
    };

    // ---- Derived views ----
    let snap_opt = snapshot();
    let err_now = snap_error();
    let paused_now = paused();
    let refreshing_now = refreshing();
    let cpu_history = cpu_hist();
    let mem_history = mem_hist();
    let rx_history = rx_hist();
    let tx_history = tx_hist();

    let tab = active_tab();

    // Filtered ports
    let filtered_ports: Vec<PerformancePortEntry> = match &ports_data() {
        Some(data) => {
            let f = ports_filter().to_lowercase();
            data.ports
                .iter()
                .filter(|p| {
                    f.is_empty()
                        || p.protocol.to_lowercase().contains(&f)
                        || p.local_address.contains(&f)
                        || p.local_port.to_string().contains(&f)
                        || p.pid.to_string().contains(&f)
                        || p.process_name.to_lowercase().contains(&f)
                        || p.exe_path.to_lowercase().contains(&f)
                })
                .cloned()
                .collect()
        }
        None => Vec::new(),
    };

    // Filtered locks
    let filtered_locks: Vec<PerformanceLockEntry> = match &locks_data() {
        Some(data) => {
            let f = locks_filter().to_lowercase();
            data.locks
                .iter()
                .filter(|l| {
                    f.is_empty()
                        || l.process_name.to_lowercase().contains(&f)
                        || l.pid.to_string().contains(&f)
                        || l.app_name.to_lowercase().contains(&f)
                        || l.exe_path.to_lowercase().contains(&f)
                        || l.status.to_lowercase().contains(&f)
                })
                .cloned()
                .collect()
        }
        None => Vec::new(),
    };

    // Filtered startup
    let filtered_startup: Vec<PerformanceStartupEntry> = match &startup_data() {
        Some(data) => {
            let f = startup_filter().to_lowercase();
            data.items
                .iter()
                .filter(|i| {
                    f.is_empty()
                        || i.name.to_lowercase().contains(&f)
                        || i.location.to_lowercase().contains(&f)
                        || i.command.to_lowercase().contains(&f)
                        || i.scope.to_lowercase().contains(&f)
                        || i.entry_type.to_lowercase().contains(&f)
                })
                .cloned()
                .collect()
        }
        None => Vec::new(),
    };

    // Windows-only notice for deep tools tabs, derived from the Overview snapshot platform.
    let is_windows = snap_opt.as_ref().map(|s| s.platform == "windows").unwrap_or(false);
    let deep_tools_windows_only = matches!(
        tab,
        PerfTab::Ports | PerfTab::Locks | PerfTab::Startup
    ) && !is_windows;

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
                        onclick: on_refresh_overview,
                        Icon { kind: IconKind::Refresh, size: 15 }
                        span { if refreshing_now { "Sampling." } else { "Refresh" } }
                    }
                }
            }

            // ---- Tabs ----
            div { class: "performance-tabs",
                PerfTabButton {
                    tab: PerfTab::Overview,
                    label: "Overview",
                    icon: IconKind::Speedometer,
                    active: tab == PerfTab::Overview,
                    on_tab: move |t| on_tab_overview(t),
                }
                PerfTabButton {
                    tab: PerfTab::Ports,
                    label: "Ports",
                    icon: IconKind::Link,
                    active: tab == PerfTab::Ports,
                    on_tab: move |t| on_tab_ports(t),
                }
                PerfTabButton {
                    tab: PerfTab::Locks,
                    label: "File Locks",
                    icon: IconKind::Lock,
                    active: tab == PerfTab::Locks,
                    on_tab: move |t| on_tab_locks(t),
                }
                PerfTabButton {
                    tab: PerfTab::Startup,
                    label: "Startup",
                    icon: IconKind::Play,
                    active: tab == PerfTab::Startup,
                    on_tab: move |t| on_tab_startup(t),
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
            }

            // ---- Overview tab ----
            if tab == PerfTab::Overview {
                if let Some(ref sc) = snap_opt {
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

            // ---- Ports tab ----
            else if tab == PerfTab::Ports {
                if deep_tools_windows_only {
                    div { class: "empty-panel", style: "margin: 24px 0;",
                        Icon { kind: IconKind::Alert, size: 20 }
                        p { "Port enumeration is Windows-only. This device runs a non-Windows platform." }
                    }
                } else {
                    div { class: "performance-deep-header",
                        div { class: "performance-deep-title",
                            Icon { kind: IconKind::Link, size: 16 }
                            span { "Listening Ports" }
                        }
                        div { class: "performance-deep-actions",
                            input {
                                class: "performance-deep-filter",
                                placeholder: "Filter by protocol, address, port, PID or process…",
                                value: ports_filter(),
                                oninput: on_filter_ports,
                            }
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                disabled: ports_refreshing(),
                                onclick: on_refresh_ports,
                                Icon { kind: IconKind::Refresh, size: 14 }
                                span { if ports_refreshing() { "Loading…" } else { "Refresh" } }
                            }
                        }
                    }
                    if let Some(data) = &ports_data() {
                        if !data.supported {
                            div { class: "cleaner-notice",
                                Icon { kind: IconKind::Alert, size: 15 }
                                span { "{data.message}" }
                            }
                        } else {
                            div { class: "performance-deed-meta",
                                span { "TCP/UDP listeners" }
                                span { "· {data.total} total, {filtered_ports.len()} shown" }
                            }
                            if filtered_ports.is_empty() {
                                div { class: "empty-panel", style: "margin: 24px 0;",
                                    p { "No listening ports match the filter." }
                                }
                            } else {
                                table { class: "performance-table",
                                    thead {
                                        tr {
                                            th { "Protocol" }
                                            th { "Local Address" }
                                            th { "Port" }
                                            th { "PID" }
                                            th { "Process" }
                                            th { "Executable" }
                                        }
                                    }
                                    tbody {
                                        for p in filtered_ports.iter() {
                                            tr { key: "{p.protocol}-{p.local_port}-{p.pid}",
                                                td { class: "performance-table-cell-mono", "{p.protocol}" }
                                                td { class: "performance-table-cell-mono", "{p.local_address}" }
                                                td { class: "performance-table-cell-mono", "{p.local_port}" }
                                                td { class: "performance-table-cell-mono", "{p.pid}" }
                                                td { "{p.process_name}" }
                                                td { class: "performance-table-cell-mono", "{p.exe_path}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-panel", style: "margin: 24px 0;",
                            p { "Click Refresh to enumerate listening ports." }
                        }
                    }
                }
            }

            // ---- File Locks tab ----
            else if tab == PerfTab::Locks {
                if deep_tools_windows_only {
                    div { class: "empty-panel", style: "margin: 24px 0;",
                        Icon { kind: IconKind::Alert, size: 20 }
                        p { "File locks are Windows-only. This device runs a non-Windows platform." }
                    }
                } else {
                    div { class: "performance-deep-header",
                        div { class: "performance-deep-title",
                            Icon { kind: IconKind::Lock, size: 16 }
                            span { "File Locks" }
                        }
                        div { class: "performance-deep-actions",
                            div { class: "performance-lock-path-row",
                                span { "Path:" }
                                input {
                                    class: "performance-lock-path-input",
                                    placeholder: "C:\\path\\to\\file.pdf",
                                    value: locks_path(),
                                    oninput: on_locks_path_input,
                                }
                                button {
                                    class: "btn-primary",
                                    r#type: "button",
                                    disabled: locks_refreshing() || locks_path().trim().is_empty(),
                                    onclick: move |_| on_check_locks(()),
                                    Icon { kind: IconKind::Search, size: 14 }
                                    span { if locks_refreshing() { "Checking…" } else { "Check" } }
                                }
                            }
                            input {
                                class: "performance-deep-filter",
                                placeholder: "Filter by process, PID, app, path…",
                                value: locks_filter(),
                                oninput: on_filter_locks,
                            }
                        }
                    }
                    if let Some(data) = &locks_data() {
                        if !data.supported {
                            div { class: "cleaner-notice",
                                Icon { kind: IconKind::Alert, size: 15 }
                                span { "{data.message}" }
                            }
                        } else {
                            div { class: "performance-deed-meta",
                                span { "Target: {data.path}" }
                                span { "· Locked: " }
                                span { if data.locked { "yes" } else { "no" } }
                                span { "· {data.locks.len()} process(es)" }
                            }
                            if !data.locked || data.locks.is_empty() {
                                div { class: "empty-panel", style: "margin: 24px 0;",
                                    Icon { kind: IconKind::Unlock, size: 24 }
                                    p { "No processes are holding this file." }
                                }
                            } else {
                                table { class: "performance-table",
                                    thead {
                                        tr {
                                            th { "Process" }
                                            th { "PID" }
                                            th { "App Name" }
                                            th { "Status" }
                                            th { "Executable" }
                                        }
                                    }
                                    tbody {
                                        for l in filtered_locks.iter() {
                                            tr { key: "{l.pid}",
                                                td { "{l.process_name}" }
                                                td { class: "performance-table-cell-mono", "{l.pid}" }
                                                td { "{l.app_name}" }
                                                td { "{l.status}" }
                                                td { class: "performance-table-cell-mono", "{l.exe_path}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-panel", style: "margin: 24px 0;",
                            p { "Enter a file path and click Check to find locks." }
                        }
                    }
                }
            }

            // ---- Startup tab ----
            else if tab == PerfTab::Startup {
                if deep_tools_windows_only {
                    div { class: "empty-panel", style: "margin: 24px 0;",
                        Icon { kind: IconKind::Alert, size: 20 }
                        p { "Startup apps are Windows-only. This device runs a non-Windows platform." }
                    }
                } else {
                    div { class: "performance-deep-header",
                        div { class: "performance-deep-title",
                            Icon { kind: IconKind::Play, size: 16 }
                            span { "Startup Apps" }
                        }
                        div { class: "performance-deep-actions",
                            input {
                                class: "performance-deep-filter",
                                placeholder: "Filter by name, location, command or scope…",
                                value: startup_filter(),
                                oninput: on_filter_startup,
                            }
                            button {
                                class: "btn-primary",
                                r#type: "button",
                                disabled: startup_refreshing(),
                                onclick: on_refresh_startup,
                                Icon { kind: IconKind::Refresh, size: 14 }
                                span { if startup_refreshing() { "Loading…" } else { "Refresh" } }
                            }
                        }
                    }
                    if let Some(data) = &startup_data() {
                        if !data.supported {
                            div { class: "cleaner-notice",
                                Icon { kind: IconKind::Alert, size: 15 }
                                span { "{data.message}" }
                            }
                        } else {
                            div { class: "performance-deed-meta",
                                span { "Auto-start entries" }
                                span { "· {data.total} total, {filtered_startup.len()} shown" }
                            }
                            if filtered_startup.is_empty() {
                                div { class: "empty-panel", style: "margin: 24px 0;",
                                    p { "No startup entries match the filter." }
                                }
                            } else {
                                table { class: "performance-table",
                                    thead {
                                        tr {
                                            th { "Name" }
                                            th { "Location" }
                                            th { "Scope" }
                                            th { "Type" }
                                            th { "Enabled" }
                                            th { "Command" }
                                        }
                                    }
                                    tbody {
                                        for s in filtered_startup.iter() {
                                            tr { key: "{s.location}-{s.name}",
                                                td { "{s.name}" }
                                                td { class: "performance-table-cell-mono", "{s.location}" }
                                                td { class: "performance-table-cell-mono", "{s.scope}" }
                                                td { class: "performance-table-cell-mono", "{s.entry_type}" }
                                                td {
                                                    span {
                                                        class: if s.enabled { "performance-startup-on" } else { "performance-startup-off" },
                                                        if s.enabled { "On" } else { "Off" }
                                                    }
                                                }
                                                td { class: "performance-table-cell-mono", "{s.command}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-panel", style: "margin: 24px 0;",
                            p { "Click Refresh to enumerate startup entries." }
                        }
                    }
                }
            }
        }
    }
}
