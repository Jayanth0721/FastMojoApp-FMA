use dioxus::prelude::*;

use crate::api::{use_api_client, VaultSearchHit};
use crate::app::{BackendHealthState, HandoffState, Route, ThemeState, UpdateState};
use crate::components::icons::{Icon, IconKind};
use crate::components::logo::Logo;
use crate::components::music_player::MusicPlayerOverlay;
use crate::components::setup_wizard::SetupWizardModal;
use crate::components::toast::{use_toast, ToastViewport};
use crate::components::update_modal::{now_epoch_ms, stamp_last_check, UpdateModal};
use crate::pages::LostAtSeaView;

fn route_display_name(route: &Route) -> &'static str {
    match route {
        Route::Home {} => "Home",
        Route::Media {} => "Media Library",
        Route::Files {} => "File Manager",
        Route::Convert {} => "Convert & PDF Studio",
        Route::Converted {} => "Converted Files",
        Route::Vault {} => "Knowledge Vault",
        Route::Settings {} => "Settings",
        Route::Tutorial {} => "Studio Guide",
        Route::Roadmap {} => "Future Work",
        Route::About {} => "About",
        Route::Trash {} => "Trash",
        Route::WatchStream { .. } => "Media Library",
        Route::MoviePartyView { .. } => "Home",
        Route::TransferView { .. } => "Home",
        Route::NotFound { .. } => "Home",
    }
}

#[component]
pub fn AppShell() -> Element {
    let mut theme = use_context::<ThemeState>();
    let mut health_state = use_context::<BackendHealthState>();
    let mut update_state = use_context::<UpdateState>();
    let mut toast = use_toast();
    let api = use_api_client();
    let api_update_nav = api.clone();
    let mut checking_update = use_signal(|| false);
    let handoff = use_context::<HandoffState>();
    let mut desktop_open = use_signal(|| true);
    let mut mobile_open = use_signal(|| false);
    let mut upcoming_modal = use_signal(|| Option::<&'static str>::None);
    let mut palette_open = use_signal(|| false);
    let mut palette_query = use_signal(String::new);
    let mut palette_active = use_signal(|| 0usize);
    let mut search_seq = use_signal(|| 0u32);
    let mut vault_hits = use_signal(Vec::<VaultSearchHit>::new);
    let mut file_hits = use_signal(Vec::<crate::api::types::FsEntry>::new);
    let current_route = use_route::<Route>();
    let nav = use_navigator();
    let theme_mode = theme.mode.read().clone();

    // Track the in-app route trail so the topbar Back button can use browser
    // history when there is a previous in-app page and fall back to Home on
    // deep-linked routes.
    let mut route_trail = use_signal(|| vec![current_route.clone()]);
    use_effect(use_reactive(&current_route, move |route| {
        let mut trail = route_trail.write();
        if trail.last() == Some(&route) {
            return;
        }
        if trail.len() >= 2 && trail[trail.len() - 2] == route {
            trail.pop();
        } else {
            trail.push(route);
        }
    }));
    let show_topbar_back = !matches!(current_route, Route::Home {});
    let hide_shell_topbar = matches!(current_route, Route::Trash {} | Route::Files {});
    let fullscreen_content = matches!(current_route, Route::Trash {} | Route::Files {});
    let back_target_label = {
        let trail = route_trail.read();
        let target = if trail.len() >= 2 {
            trail[trail.len() - 2].clone()
        } else {
            Route::Home {}
        };
        format!("Back to {}", route_display_name(&target))
    };

    // Global Ctrl+K / Cmd+K shortcut & Escape close
    use_effect(move || {
        spawn(async move {
            let mut eval = document::eval(
                r#"
                if (!window.__fastmojo_cmd_listener) {
                    window.__fastmojo_cmd_listener = true;
                    document.addEventListener('keydown', function(e) {
                        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
                            e.preventDefault();
                            dioxus.send('toggle');
                        } else if (e.key === 'Escape') {
                            dioxus.send('close');
                        }
                    });
                }
                "#,
            );
            while let Ok(cmd) = eval.recv::<String>().await {
                if cmd == "toggle" {
                    let will_open = !palette_open();
                    palette_query.set(String::new());
                    palette_active.set(0);
                    search_seq.set(search_seq().wrapping_add(1));
                    vault_hits.set(Vec::new());
                    file_hits.set(Vec::new());
                    palette_open.set(will_open);
                    if !will_open {
                        let _ = document::eval(
                            "var el = document.getElementById('cmd-trigger-btn'); if (el) el.focus();",
                        );
                    }
                } else if cmd == "close" {
                    let was_palette = palette_open();
                    palette_open.set(false);
                    mobile_open.set(false);
                    if was_palette {
                        let _ = document::eval(
                            "var el = document.getElementById('cmd-trigger-btn'); if (el) el.focus();",
                        );
                    }
                }
            }
        });
    });

    let health_is_pending = health_state.health.read().is_none();
    let (status_dot_cls, status_title, status_sub) = match health_state.health.read().as_ref() {
        Some(Ok(_)) => ("online", "Local Mode", "Ready"),
        Some(Err(_)) => ("offline", "Local Mode", "Offline"),
        None => ("pending", "FastMojo", ""),
    };
    let health_version = match health_state.health.read().as_ref() {
        Some(Ok(info)) if !info.version.trim().is_empty() => {
            info.version.trim().trim_start_matches('v').to_string()
        }
        _ => String::new(),
    };

    // Full-screen Lost at Sea whenever backend is down (keeping /settings accessible).
    if matches!(health_state.health.read().as_ref(), Some(Err(_)))
        && !matches!(current_route, Route::Settings {} | Route::NotFound { .. })
    {
        return rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                subtitle: "The FastMojoApp server isn't responding right now. Give it a shake or click Retry Connection.".to_string(),
                cta_label: "Retry Connection".to_string(),
                on_cta: {
                    let api = api.clone();
                    move |_| {
                        let api = api.clone();
                        spawn(async move {
                            let res = api.health().await;
                            health_state.health.set(Some(res));
                        });
                    }
                },
                secondary_label: Some("Settings".to_string()),
                on_secondary: move |_| {
                    nav.push(Route::Settings {});
                },
            }
        };
    }

    let search_placeholder = match current_route {
        Route::Media {} => "Search media, audio, or images…",
        Route::Convert {} => "Search tools, PDF studio, or formats…",
        Route::Vault {} => "Search notes or jump to workspace…",
        _ => "Search anything…",
    };

    let q = palette_query.read().trim().to_lowercase();

    struct CmdEntry {
        label: &'static str,
        hint: &'static str,
        icon: IconKind,
        route: Option<Route>,
        is_theme: bool,
        is_refresh: bool,
    }

    let commands = [
        CmdEntry {
            label: "Home Dashboard",
            hint: "Quick Actions & Recent Files",
            icon: IconKind::Home,
            route: Some(Route::Home {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Media Library",
            hint: "Videos, Audio, Photos & NAS",
            icon: IconKind::Media,
            route: Some(Route::Media {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "File Manager",
            hint: "Workspace Files, Drives & Wi-Fi Transfer",
            icon: IconKind::Folder,
            route: Some(Route::Files {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Convert & PDF Studio",
            hint: "Convert, Scan, Merge, Sign & OCR",
            icon: IconKind::Convert,
            route: Some(Route::Convert {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Knowledge Vault",
            hint: "Markdown Notes & Graph",
            icon: IconKind::Vault,
            route: Some(Route::Vault {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Settings & Server",
            hint: "Appearance, NAS & Diagnostics",
            icon: IconKind::Settings,
            route: Some(Route::Settings {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Converted Files",
            hint: "Browse & preview all converted outputs",
            icon: IconKind::Archive,
            route: Some(Route::Converted {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Studio Guide",
            hint: "Help & Keyboard Shortcuts",
            icon: IconKind::File,
            route: Some(Route::Tutorial {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Trash / Recycle Bin",
            hint: "Restore or empty deleted files",
            icon: IconKind::Trash,
            route: Some(Route::Trash {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "About",
            hint: "Open Source, License & Contributing",
            icon: IconKind::InfoCircle,
            route: Some(Route::About {}),
            is_theme: false,
            is_refresh: false,
        },
        CmdEntry {
            label: "Refresh Workspace",
            hint: "Reload current view",
            icon: IconKind::Refresh,
            route: None,
            is_theme: false,
            is_refresh: true,
        },
        CmdEntry {
            label: match theme_mode.as_str() {
                "light" => "Switch to Dark Professional",
                "dark" => "Switch to Flux Modern Glass",
                _ => "Switch to Light Professional",
            },
            hint: "Appearance Theme",
            icon: match theme_mode.as_str() {
                "light" => IconKind::Moon,
                "dark" => IconKind::Layers,
                _ => IconKind::Sun,
            },
            route: None,
            is_theme: true,
            is_refresh: false,
        },
    ];

    let sidebar_class = {
        let mut cls = String::from("sidebar");
        if !desktop_open() || show_topbar_back {
            cls.push_str(" is-collapsed");
        }
        if mobile_open() && !show_topbar_back {
            cls.push_str(" is-open");
        }
        cls
    };

    let shell_class = {
        let mut cls = String::from("app app-shell");
        if theme_mode == "dark" {
            cls.push_str(" dark");
        } else if theme_mode == "flux" {
            cls.push_str(" flux");
        } else if theme_mode == "glass" {
            cls.push_str(" glass");
        }
        if !desktop_open() || show_topbar_back {
            cls.push_str(" is-sidebar-collapsed");
        }
        cls
    };

    rsx! {
        div {
            class: "{shell_class}",
            "data-theme": "{theme_mode}",

            if mobile_open() {
                div {
                    class: "sidebar-backdrop",
                    onclick: move |_| mobile_open.set(false),
                }
            }

            // Left Persistent / Collapsible Navigation Sidebar
            aside {
                class: "{sidebar_class}",
                aria_label: "Main navigation",

                div { class: "sidebar-top",
                    Link {
                        class: "brand",
                        to: Route::Home {},
                        onclick: move |_| mobile_open.set(false),
                        Logo { compact: true }
                        span { class: "brand-title", "FastMojo" }
                    }
                    button {
                        class: "icon-button sm desktop-only-btn",
                        title: "Collapse menu bar",
                        aria_label: "Collapse menu bar",
                        onclick: move |_| desktop_open.set(false),
                        Icon { kind: IconKind::Menu, size: 16 }
                    }
                    button {
                        class: "icon-button sm mobile-only-btn",
                        title: "Close menu bar",
                        aria_label: "Close menu bar",
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Close, size: 16 }
                    }
                }

                nav { class: "sidebar-nav",
                    Link {
                        class: if matches!(current_route, Route::Home {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Home {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Home, size: 17 }
                        span { "Home" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Media {}) { "sidebar-link ws-media active" } else { "sidebar-link ws-media" },
                        to: Route::Media {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Media, size: 17 }
                        span { "Media" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Files {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Files {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Folder, size: 17 }
                        span { "Files" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Convert {}) { "sidebar-link ws-convert active" } else { "sidebar-link ws-convert" },
                        to: Route::Convert {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Convert, size: 17 }
                        span { "Convert" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Vault {}) { "sidebar-link ws-vault active" } else { "sidebar-link ws-vault" },
                        to: Route::Vault {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Vault, size: 17 }
                        span { "Vault" }
                    }
                    button {
                        class: "sidebar-link",
                        r#type: "button",
                        onclick: move |_| {
                            mobile_open.set(false);
                            upcoming_modal.set(Some("cleaner"));
                        },
                        Icon { kind: IconKind::Sliders, size: 17 }
                        span { style: "flex: 1; text-align: left;", "Cleaner" }
                        span { class: "sidebar-soon-badge", "Soon" }
                    }
                    button {
                        class: "sidebar-link",
                        r#type: "button",
                        onclick: move |_| {
                            mobile_open.set(false);
                            upcoming_modal.set(Some("performance"));
                        },
                        Icon { kind: IconKind::Speedometer, size: 17 }
                        span { style: "flex: 1; text-align: left;", "Performance" }
                        span { class: "sidebar-soon-badge", "Soon" }
                    }

                    div { class: "sidebar-divider" }

                    Link {
                        class: if matches!(current_route, Route::Settings {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Settings {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Settings, size: 17 }
                        span { "Settings" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Tutorial {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Tutorial {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::File, size: 17 }
                        span { "Guide" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Roadmap {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Roadmap {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::List, size: 17 }
                        span { "Future Work" }
                    }
                    Link {
                        class: if matches!(current_route, Route::About {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::About {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::InfoCircle, size: 17 }
                        span { "About" }
                    }
                    button {
                        class: "sidebar-link",
                        r#type: "button",
                        disabled: checking_update(),
                        title: "Check GitHub Releases for app updates",
                        onclick: move |_| {
                            mobile_open.set(false);
                            let api = api_update_nav.clone();
                            checking_update.set(true);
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
                                checking_update.set(false);
                            });
                        },
                        Icon { kind: IconKind::Download, size: 17 }
                        span { if checking_update() { "Checking…" } else { "Check for Updates" } }
                    }
                    button {
                        class: "sidebar-link",
                        title: "Refresh current workspace",
                        onclick: move |_| {
                            mobile_open.set(false);
                            spawn(async move {
                                let _ = document::eval("window.location.reload();");
                            });
                        },
                        Icon { kind: IconKind::Refresh, size: 17 }
                        span { "Refresh" }
                    }
                }

                div { class: "sidebar-footer",
                    button {
                        class: "sidebar-link sidebar-theme-toggle",
                        r#type: "button",
                        title: match theme_mode.as_str() {
                            "light" => "Theme: Light — tap to switch to Dark",
                            "dark" => "Theme: Dark — tap to switch to Flux",
                            "flux" => "Theme: Flux — tap to switch to Glass",
                            _ => "Theme: Glass — tap to switch to Light",
                        },
                        aria_label: "Switch color theme",
                        onclick: move |_| {
                            let next = match theme.mode.read().as_str() {
                                "light" => "dark",
                                "dark" => "flux",
                                "flux" => "glass",
                                _ => "light",
                            };
                            theme.mode.set(next.to_string());
                        },
                        Icon {
                            kind: match theme_mode.as_str() {
                                "light" => IconKind::Sun,
                                "dark" => IconKind::Moon,
                                "flux" => IconKind::Layers,
                                _ => IconKind::Eye,
                            },
                            size: 17
                        }
                        span {
                            {
                                match theme_mode.as_str() {
                                    "light" => "Theme: Light",
                                    "dark" => "Theme: Dark",
                                    "flux" => "Theme: Flux",
                                    _ => "Theme: Glass",
                                }
                            }
                        }
                    }

                    Link {
                        class: "local-status-box",
                        to: Route::Settings {},
                        title: "Backend status & server settings",
                        onclick: move |_| mobile_open.set(false),
                        if health_is_pending {
                            Logo { compact: true }
                            div { class: "local-status-text",
                                strong { "FastMojo" }
                            }
                        } else {
                            span { class: "local-status-dot {status_dot_cls}" }
                            div { class: "local-status-text",
                                strong { "{status_title}" }
                                span { "{status_sub}" }
                                if !health_version.is_empty() {
                                    span { class: "local-status-version", "v{health_version}" }
                                }
                            }
                        }
                    }
                }
            }

            // Right Workspace Shell (Sticky Search Header + Page Canvas)
            div { class: "workspace-shell",
                if !hide_shell_topbar {
                header { class: "topbar",
                    div { class: "topbar-left",
                        if show_topbar_back {
                            button {
                                class: "icon-button topbar-back-btn",
                                r#type: "button",
                                title: "Back to Home",
                                aria_label: "Back to Home",
                                onclick: move |_| {
                                    mobile_open.set(false);
                                    let nav_c = nav.clone();
                                    spawn(async move {
                                        let handled = document::eval(
                                            "var r=document.getElementById('fs-explorer-root');if(r&&r.getAttribute('data-can-handle-back')==='1'){var b=document.getElementById('fs-back-intercept-btn');if(b){b.click();return true;}}return false;"
                                        ).await.ok().and_then(|v| v.as_bool()).unwrap_or(false);
                                        if !handled {
                                            nav_c.replace(Route::Home {});
                                        }
                                    });
                                },
                                Icon { kind: IconKind::ChevronLeft, size: 20 }
                            }
                        } else {
                            button {
                                class: "icon-button desktop-only-btn",
                                title: if desktop_open() { "Collapse menu bar" } else { "Open menu bar" },
                                aria_label: if desktop_open() { "Collapse menu bar" } else { "Open menu bar" },
                                aria_expanded: desktop_open(),
                                onclick: move |_| desktop_open.set(!desktop_open()),
                                Icon { kind: IconKind::Menu, size: 18 }
                            }
                            button {
                                class: "icon-button mobile-only-btn",
                                title: if mobile_open() { "Close menu bar" } else { "Open menu bar" },
                                aria_label: if mobile_open() { "Close menu bar" } else { "Open menu bar" },
                                aria_expanded: mobile_open(),
                                onclick: move |_| mobile_open.set(!mobile_open()),
                                if mobile_open() {
                                    Icon { kind: IconKind::Close, size: 18 }
                                } else {
                                    Icon { kind: IconKind::Menu, size: 18 }
                                }
                            }
                        }

                        button {
                            id: "cmd-trigger-btn",
                            class: "cmd-trigger",
                            r#type: "button",
                            title: "Quick Search & Command Palette (Ctrl+K)",
                            aria_label: "Open search and command palette",
                            "aria-haspopup": "dialog",
                            "aria-expanded": if palette_open() { "true" } else { "false" },
                            onclick: move |_| {
                                palette_query.set(String::new());
                                palette_active.set(0);
                                search_seq.set(search_seq().wrapping_add(1));
                                vault_hits.set(Vec::new());
                                file_hits.set(Vec::new());
                                palette_open.set(true);
                            },
                            Icon { kind: IconKind::Search, size: 16 }
                            span { class: "cmd-trigger-text", "{search_placeholder}" }
                            kbd { class: "cmd-kbd", "Ctrl K" }
                        }
                    }
                }
                }

                main { class: if fullscreen_content { "main-content is-fullscreen-page" } else { "main-content" },
                    ErrorBoundary {
                        handle_error: move |errors: ErrorContext| {
                            rsx! {
                                LostAtSeaView {
                                    is_fullscreen: true,
                                    digits: "404".to_string(),
                                    heading_tag: "Lost at Sea".to_string(),
                                    subtitle: "Something unexpected drifted off course in the workspace — recover cleanly or jump home.".to_string(),
                                    cta_label: "Recover Workspace".to_string(),
                                    on_cta: move |_| {
                                        errors.clear_errors();
                                        nav.push(Route::Home {});
                                    },
                                }
                            }
                        },
                        Outlet::<Route> {}
                    }
                }
            }

            if palette_open() {
                {
                    #[derive(Clone)]
                    enum PaletteAction {
                        Nav(Route),
                        Theme,
                        Refresh,
                        Vault(String),
                        File(String),
                    }
                    struct PaletteItem {
                        id: String,
                        label: String,
                        hint: String,
                        icon: IconKind,
                        action: PaletteAction,
                    }

                    let mut items: Vec<PaletteItem> = Vec::new();
                    for cmd in commands {
                        if q.is_empty()
                            || cmd.label.to_lowercase().contains(&q)
                            || cmd.hint.to_lowercase().contains(&q)
                        {
                            let action = if cmd.is_theme {
                                PaletteAction::Theme
                            } else if cmd.is_refresh {
                                PaletteAction::Refresh
                            } else if let Some(rt) = cmd.route {
                                PaletteAction::Nav(rt)
                            } else {
                                continue;
                            };
                            items.push(PaletteItem {
                                id: format!("cmd-opt-{}", items.len()),
                                label: cmd.label.to_string(),
                                hint: cmd.hint.to_string(),
                                icon: cmd.icon,
                                action,
                            });
                        }
                    }
                    for hit in vault_hits.read().iter().cloned() {
                        items.push(PaletteItem {
                            id: format!("cmd-opt-{}", items.len()),
                            label: hit.path.clone(),
                            hint: hit.snippet,
                            icon: IconKind::Vault,
                            action: PaletteAction::Vault(hit.path),
                        });
                    }
                    for entry in file_hits.read().iter().cloned() {
                        let ic = if entry.is_dir {
                            IconKind::Folder
                        } else if entry.kind == "video" {
                            IconKind::Media
                        } else if entry.kind == "audio" {
                            IconKind::Music
                        } else if entry.kind == "image" {
                            IconKind::Image
                        } else {
                            IconKind::File
                        };
                        items.push(PaletteItem {
                            id: format!("cmd-opt-{}", items.len()),
                            label: entry.name.clone(),
                            hint: entry.path.clone(),
                            icon: ic,
                            action: PaletteAction::File(entry.name),
                        });
                    }

                    let total_items = items.len();
                    let clamped_idx = if total_items == 0 {
                        0
                    } else {
                        palette_active().min(total_items - 1)
                    };
                    let active_desc_id = if total_items > 0 {
                        items[clamped_idx].id.clone()
                    } else {
                        String::new()
                    };
                    let status_text = if total_items == 0 {
                        "No matching commands or notes".to_string()
                    } else if total_items == 1 {
                        "1 result available".to_string()
                    } else {
                        format!("{total_items} results available")
                    };
                    let enter_actions: Vec<PaletteAction> =
                        items.iter().map(|i| i.action.clone()).collect();
                    let nav_enter = nav.clone();
                    let handoff_enter = handoff.clone();

                    rsx! {
                        div {
                            class: "modal-backdrop cmd-backdrop",
                            onclick: move |_| {
                                palette_open.set(false);
                                let _ = document::eval(
                                    "var el = document.getElementById('cmd-trigger-btn'); if (el) el.focus();",
                                );
                            },
                            div {
                                class: "cmd-palette",
                                role: "dialog",
                                aria_modal: "true",
                                aria_label: "Search and commands",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "cmd-input-row",
                                    label { class: "sr-only", r#for: "cmd-palette-input", "Search workspaces, commands, or vault notes" }
                                    Icon { kind: IconKind::Search, size: 16 }
                                    input {
                                        id: "cmd-palette-input",
                                        class: "cmd-input",
                                        r#type: "search",
                                        role: "combobox",
                                        "aria-autocomplete": "list",
                                        "aria-controls": "cmd-palette-listbox",
                                        "aria-expanded": "true",
                                        "aria-activedescendant": "{active_desc_id}",
                                        aria_label: "Search workspaces, commands, or vault notes",
                                        autocomplete: "off",
                                        spellcheck: "false",
                                        placeholder: "Type a workspace, command, or vault note text…",
                                        autofocus: true,
                                        value: "{palette_query}",
                                        oninput: {
                                            let api = api.clone();
                                            move |e| {
                                                let val = e.value();
                                                palette_query.set(val.clone());
                                                palette_active.set(0);
                                                let seq = search_seq().wrapping_add(1);
                                                search_seq.set(seq);
                                                let trimmed = val.trim().to_string();
                                                if trimmed.len() < 2 {
                                                    vault_hits.set(Vec::new());
                                                    file_hits.set(Vec::new());
                                                } else {
                                                    let api_v = api.clone();
                                                    let trimmed_v = trimmed.clone();
                                                    spawn(async move {
                                                        let res = api_v.search_vault(&trimmed_v).await;
                                                        if *search_seq.peek() == seq {
                                                            match res {
                                                                Ok(hits) => vault_hits.set(hits),
                                                                Err(_) => vault_hits.set(Vec::new()),
                                                            }
                                                        }
                                                    });
                                                    let api_f = api.clone();
                                                    spawn(async move {
                                                        let res = api_f.fs_search(&trimmed, None, 12, false).await;
                                                        if *search_seq.peek() == seq {
                                                            match res {
                                                                Ok(r) => file_hits.set(r.entries),
                                                                Err(_) => file_hits.set(Vec::new()),
                                                            }
                                                        }
                                                    });
                                                }
                                            }
                                        },
                                        onkeydown: move |e| {
                                            match e.key() {
                                                Key::ArrowDown => {
                                                    e.prevent_default();
                                                    if total_items > 0 {
                                                        palette_active.set((clamped_idx + 1) % total_items);
                                                    }
                                                }
                                                Key::ArrowUp => {
                                                    e.prevent_default();
                                                    if total_items > 0 {
                                                        palette_active.set(
                                                            if clamped_idx == 0 {
                                                                total_items - 1
                                                            } else {
                                                                clamped_idx - 1
                                                            }
                                                        );
                                                    }
                                                }
                                                Key::Enter => {
                                                    if let Some(act) = enter_actions.get(clamped_idx).cloned() {
                                                        e.prevent_default();
                                                        let mut handoff_c = handoff_enter.clone();
                                                        match act {
                                                            PaletteAction::Theme => {
                                                                let next_t = match theme.mode.read().as_str() {
                                                                    "light" => "dark",
                                                                    "dark" => "flux",
                                                                    "flux" => "glass",
                                                                    _ => "light",
                                                                };
                                                                theme.mode.set(next_t.to_string());
                                                            }
                                                            PaletteAction::Refresh => {
                                                                spawn(async move {
                                                                    let _ = document::eval("window.location.reload();");
                                                                });
                                                            }
                                                            PaletteAction::Nav(rt) => {
                                                                nav_enter.push(rt);
                                                            }
                                                            PaletteAction::Vault(target_path) => {
                                                                {
                                                                    let mut pw = handoff_c.pending.write();
                                                                    pw.vault_open_path = Some(target_path);
                                                                }
                                                                nav_enter.push(Route::Vault {});
                                                            }
                                                            PaletteAction::File(file_q) => {
                                                                {
                                                                    let mut pw = handoff_c.pending.write();
                                                                    pw.fs_search_query = Some(file_q);
                                                                }
                                                                nav_enter.push(Route::Files {});
                                                            }
                                                        }
                                                        palette_open.set(false);
                                                    }
                                                }
                                                Key::Escape => {
                                                    e.prevent_default();
                                                    palette_open.set(false);
                                                    let _ = document::eval(
                                                        "var el = document.getElementById('cmd-trigger-btn'); if (el) el.focus();",
                                                    );
                                                }
                                                _ => {}
                                            }
                                        },
                                    }
                                    if !palette_query.read().is_empty() {
                                        button {
                                            class: "cmd-clear-btn",
                                            r#type: "button",
                                            title: "Clear search",
                                            aria_label: "Clear search query",
                                            onclick: move |_| {
                                                palette_query.set(String::new());
                                                palette_active.set(0);
                                                search_seq.set(search_seq().wrapping_add(1));
                                                vault_hits.set(Vec::new());
                                                file_hits.set(Vec::new());
                                                let _ = document::eval(
                                                    "var inp = document.getElementById('cmd-palette-input'); if (inp) inp.focus();",
                                                );
                                            },
                                            "Clear"
                                        }
                                    }
                                    button {
                                        class: "icon-button sm",
                                        r#type: "button",
                                        title: "Close search (Esc)",
                                        aria_label: "Close search",
                                        onclick: move |_| {
                                            palette_open.set(false);
                                            let _ = document::eval(
                                                "var el = document.getElementById('cmd-trigger-btn'); if (el) el.focus();",
                                            );
                                        },
                                        Icon { kind: IconKind::Close, size: 15 }
                                    }
                                }
                                div {
                                    class: "sr-only",
                                    role: "status",
                                    "aria-live": "polite",
                                    "{status_text}"
                                }
                                div {
                                    id: "cmd-palette-listbox",
                                    class: "cmd-list",
                                    role: "listbox",
                                    aria_label: "Search results",
                                    if items.is_empty() {
                                        div { class: "cmd-empty", "No matching workspaces, commands, or notes." }
                                    }
                                    for (idx, item) in items.into_iter().enumerate() {
                                        {
                                            let action = item.action;
                                            let is_active = idx == clamped_idx;
                                            let nav_c = nav.clone();
                                            let mut handoff_c = handoff.clone();
                                            rsx! {
                                                button {
                                                    key: "{item.id}",
                                                    id: "{item.id}",
                                                    class: if is_active { "cmd-item is-active" } else { "cmd-item" },
                                                    r#type: "button",
                                                    role: "option",
                                                    aria_selected: is_active,
                                                    onmouseenter: move |_| palette_active.set(idx),
                                                    onclick: move |_| {
                                                        match action.clone() {
                                                            PaletteAction::Theme => {
                                                                let next_t = match theme.mode.read().as_str() {
                                                                    "light" => "dark",
                                                                    "dark" => "flux",
                                                                    "flux" => "glass",
                                                                    _ => "light",
                                                                };
                                                                theme.mode.set(next_t.to_string());
                                                            }
                                                            PaletteAction::Refresh => {
                                                                spawn(async move {
                                                                    let _ = document::eval("window.location.reload();");
                                                                });
                                                            }
                                                            PaletteAction::Nav(rt) => {
                                                                nav_c.push(rt);
                                                            }
                                                            PaletteAction::Vault(target_path) => {
                                                                {
                                                                    let mut pw = handoff_c.pending.write();
                                                                    pw.vault_open_path = Some(target_path);
                                                                }
                                                                nav_c.push(Route::Vault {});
                                                            }
                                                            PaletteAction::File(file_q) => {
                                                                {
                                                                    let mut pw = handoff_c.pending.write();
                                                                    pw.fs_search_query = Some(file_q);
                                                                }
                                                                nav_c.push(Route::Files {});
                                                            }
                                                        }
                                                        palette_open.set(false);
                                                    },
                                                    span { class: "cmd-item-icon",
                                                        Icon { kind: item.icon, size: 16 }
                                                    }
                                                    span { class: "cmd-item-label", "{item.label}" }
                                                    span { class: "cmd-item-hint", "{item.hint}" }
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

            if let Some(kind) = upcoming_modal() {
                div {
                    class: "fma-upcoming-backdrop",
                    onclick: move |_| upcoming_modal.set(None),
                    div {
                        class: "fma-upcoming-card",
                        role: "dialog",
                        "aria-modal": "true",
                        onclick: move |e: MouseEvent| e.stop_propagation(),
                        div { class: "fma-upcoming-head",
                            div { class: "fma-upcoming-icon",
                                Icon {
                                    kind: if kind == "cleaner" { IconKind::Sliders } else { IconKind::Speedometer },
                                    size: 22,
                                }
                            }
                            div { style: "min-width: 0; flex: 1;",
                                div { class: "fma-upcoming-pill", "UPCOMING" }
                                h3 { class: "fma-upcoming-title",
                                    if kind == "cleaner" {
                                        "Storage Cleaner"
                                    } else {
                                        "Performance Monitor"
                                    }
                                }
                            }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                aria_label: "Close",
                                onclick: move |_| upcoming_modal.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        if kind == "cleaner" {
                            p { class: "fma-upcoming-desc",
                                "TreeSize-style folder space explorer and Revo-inspired safe leftover/junk cleaner — 100% local and offline."
                            }
                            ul { class: "fma-upcoming-list",
                                li { "Visual folder & file size breakdown (find huge APKs, caches, downloads fast)" }
                                li { "Duplicate photo/video/PDF detector (size + partial hash)" }
                                li { "Windows leftover & uninstall scan; Android safe cache/orphan folder scan" }
                            }
                        } else {
                            p { class: "fma-upcoming-desc",
                                "Cross-platform Rust Task Manager — live CPU, RAM, disk, network, temps, and running process insights."
                            }
                            ul { class: "fma-upcoming-list",
                                li { "Windows: inspired by RustWTM (process tree, GPU/disk/net timelines, port & lock inspector)" }
                                li { "Android: inspired by android-rust-taskmanager (Basic Mode built-in + optional Shizuku / Wireless Debugging for per-app CPU & temps)" }
                                li { "Zero background telemetry — all metrics stay on your device" }
                            }
                        }
                        div { class: "fma-upcoming-foot",
                            button {
                                class: "btn btn-primary",
                                r#type: "button",
                                onclick: move |_| upcoming_modal.set(None),
                                "Got it"
                            }
                        }
                    }
                }
            }

            SetupWizardModal {}
            UpdateModal {}
            MusicPlayerOverlay {}
            ToastViewport {}
        }
    }
}
