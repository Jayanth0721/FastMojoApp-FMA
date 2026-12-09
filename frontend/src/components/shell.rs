use dioxus::prelude::*;

use crate::api::{use_api_client, VaultSearchHit};
use crate::app::{BackendHealthState, HandoffState, Route, ThemeState};
use crate::components::icons::{Icon, IconKind};
use crate::components::logo::Logo;
use crate::components::setup_wizard::SetupWizardModal;
use crate::components::toast::ToastViewport;
use crate::pages::LostAtSeaView;

#[component]
pub fn AppShell() -> Element {
    let mut theme = use_context::<ThemeState>();
    let mut health_state = use_context::<BackendHealthState>();
    let api = use_api_client();
    let handoff = use_context::<HandoffState>();
    let mut desktop_open = use_signal(|| true);
    let mut mobile_open = use_signal(|| false);
    let mut palette_open = use_signal(|| false);
    let mut palette_query = use_signal(String::new);
    let mut vault_hits = use_signal(Vec::<VaultSearchHit>::new);
    let current_route = use_route::<Route>();
    let nav = use_navigator();
    let theme_mode = theme.mode.read().clone();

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
                    palette_query.set(String::new());
                    vault_hits.set(Vec::new());
                    palette_open.set(!palette_open());
                } else if cmd == "close" {
                    palette_open.set(false);
                    mobile_open.set(false);
                }
            }
        });
    });

    let (status_dot_cls, status_title, status_sub) = match health_state.health.read().as_ref() {
        Some(Ok(_)) => ("online", "Local Mode", "Ready"),
        Some(Err(_)) => ("offline", "Local Mode", "Offline"),
        None => ("pending", "Local Mode", "Connecting…"),
    };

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
            label: "Studio Guide",
            hint: "Help & Keyboard Shortcuts",
            icon: IconKind::File,
            route: Some(Route::Tutorial {}),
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
        if !desktop_open() {
            cls.push_str(" is-collapsed");
        }
        if mobile_open() {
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
        }
        if !desktop_open() {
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
                        Icon { kind: IconKind::ChevronLeft, size: 16 }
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
                    Link {
                        class: if matches!(current_route, Route::Settings {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Settings {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::Settings, size: 17 }
                        span { "Settings" }
                    }

                    div { class: "sidebar-divider" }

                    Link {
                        class: if matches!(current_route, Route::Tutorial {}) { "sidebar-link active" } else { "sidebar-link" },
                        to: Route::Tutorial {},
                        onclick: move |_| mobile_open.set(false),
                        Icon { kind: IconKind::InfoCircle, size: 17 }
                        span { "Guide" }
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
                    Link {
                        class: "local-status-box",
                        to: Route::Settings {},
                        title: "Backend status & server settings",
                        onclick: move |_| mobile_open.set(false),
                        span { class: "local-status-dot {status_dot_cls}" }
                        div { class: "local-status-text",
                            strong { "{status_title}" }
                            span { "{status_sub}" }
                        }
                    }
                }
            }

            // Right Workspace Shell (Sticky Search Header + Page Canvas)
            div { class: "workspace-shell",
                header { class: "topbar",
                    div { class: "topbar-left",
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

                        if !desktop_open() {
                            Link { class: "brand desktop-only-brand", to: Route::Home {},
                                Logo { compact: true }
                            }
                        }

                        button {
                            class: "cmd-trigger",
                            title: "Quick Search & Command Palette (Ctrl+K)",
                            onclick: move |_| {
                                palette_query.set(String::new());
                                palette_open.set(true);
                            },
                            Icon { kind: IconKind::Search, size: 15 }
                            span { class: "cmd-trigger-text", "{search_placeholder}" }
                            kbd { class: "cmd-kbd", "Ctrl K" }
                        }
                    }

                    div { class: "topbar-actions",
                        div {
                            class: "theme-switcher",
                            role: "group",
                            aria_label: "Color theme",
                            button {
                                class: if theme_mode == "light" { "theme-opt active-light" } else { "theme-opt" },
                                aria_pressed: theme_mode == "light",
                                title: "Switch to Light Professional theme",
                                onclick: move |_| theme.mode.set("light".to_string()),
                                Icon { kind: IconKind::Sun, size: 14 }
                                span { "Light" }
                            }
                            button {
                                class: if theme_mode == "dark" { "theme-opt active-dark" } else { "theme-opt" },
                                aria_pressed: theme_mode == "dark",
                                title: "Switch to Dark Professional theme",
                                onclick: move |_| theme.mode.set("dark".to_string()),
                                Icon { kind: IconKind::Moon, size: 14 }
                                span { "Dark" }
                            }
                            button {
                                class: if theme_mode == "flux" { "theme-opt active-flux" } else { "theme-opt" },
                                aria_pressed: theme_mode == "flux",
                                title: "Switch to Flux Modern Glass theme",
                                onclick: move |_| theme.mode.set("flux".to_string()),
                                Icon { kind: IconKind::Layers, size: 14 }
                                span { "Flux" }
                            }
                        }
                    }
                }

                main { class: "main-content",
                    ErrorBoundary {
                        handle_error: move |errors: ErrorContext| {
                            rsx! {
                                LostAtSeaView {
                                    digits: "500".to_string(),
                                    heading_tag: "500 — Something Went Wrong".to_string(),
                                    subtitle: "Something unexpected drifted off course in the workspace — recover cleanly or jump home.".to_string(),
                                    cta_label: "Recover Workspace".to_string(),
                                    on_cta: move |_| {
                                        errors.clear_errors();
                                        nav.push(Route::Home {});
                                    },
                                }
                            }
                        },
                        if matches!(health_state.health.read().as_ref(), Some(Err(_)))
                            && !matches!(current_route, Route::Settings {} | Route::NotFound { .. })
                        {
                            LostAtSeaView {
                                digits: "503".to_string(),
                                heading_tag: "Server Down — Lost at Sea".to_string(),
                                subtitle: "The FastMojoApp backend isn't responding right now — click Retry Connection or check Server Settings.".to_string(),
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
                        } else {
                            Outlet::<Route> {}
                        }
                    }
                }
            }

            if palette_open() {
                div {
                    class: "modal-backdrop cmd-backdrop",
                    onclick: move |_| palette_open.set(false),
                    div {
                        class: "cmd-palette",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "cmd-input-row",
                            Icon { kind: IconKind::Search, size: 16 }
                            input {
                                class: "cmd-input",
                                placeholder: "Type a workspace, command, or vault note text…",
                                autofocus: true,
                                value: "{palette_query}",
                                oninput: {
                                    let api = api.clone();
                                    move |e| {
                                        let val = e.value();
                                        palette_query.set(val.clone());
                                        let trimmed = val.trim().to_string();
                                        if trimmed.len() < 2 {
                                            vault_hits.set(Vec::new());
                                        } else {
                                            let api = api.clone();
                                            spawn(async move {
                                                match api.search_vault(&trimmed).await {
                                                    Ok(hits) => vault_hits.set(hits),
                                                    Err(_) => vault_hits.set(Vec::new()),
                                                }
                                            });
                                        }
                                    }
                                },
                            }
                            button {
                                class: "icon-button xs",
                                onclick: move |_| palette_open.set(false),
                                Icon { kind: IconKind::Close, size: 14 }
                            }
                        }
                        div { class: "cmd-list",
                            for cmd in commands {
                                if q.is_empty() || cmd.label.to_lowercase().contains(&q) || cmd.hint.to_lowercase().contains(&q) {
                                    {
                                        let route_target = cmd.route.clone();
                                        let is_theme = cmd.is_theme;
                                        let is_refresh = cmd.is_refresh;
                                        rsx! {
                                            button {
                                                key: "{cmd.label}",
                                                class: "cmd-item",
                                                onclick: move |_| {
                                                    if is_theme {
                                                        let next_t = match theme.mode.read().as_str() {
                                                            "light" => "dark",
                                                            "dark" => "flux",
                                                            _ => "light",
                                                        };
                                                        theme.mode.set(next_t.to_string());
                                                    } else if is_refresh {
                                                        spawn(async move {
                                                            let _ = document::eval("window.location.reload();");
                                                        });
                                                    } else if let Some(ref rt) = route_target {
                                                        nav.push(rt.clone());
                                                    }
                                                    palette_open.set(false);
                                                },
                                                span { class: "cmd-item-icon",
                                                    Icon { kind: cmd.icon, size: 16 }
                                                }
                                                span { class: "cmd-item-label", "{cmd.label}" }
                                                span { class: "cmd-item-hint", "{cmd.hint}" }
                                            }
                                        }
                                    }
                                }
                            }
                            for hit in vault_hits.read().iter().cloned() {
                                {
                                    let target_path = hit.path.clone();
                                    let nav = nav.clone();
                                    let mut handoff = handoff.clone();
                                    rsx! {
                                        button {
                                            key: "vault-{target_path}",
                                            class: "cmd-item",
                                            onclick: move |_| {
                                                {
                                                    let mut pw = handoff.pending.write();
                                                    pw.vault_open_path = Some(target_path.clone());
                                                }
                                                nav.push(Route::Vault {});
                                                palette_open.set(false);
                                            },
                                            span { class: "cmd-item-icon",
                                                Icon { kind: IconKind::Vault, size: 16 }
                                            }
                                            span { class: "cmd-item-label", "{hit.path}" }
                                            span { class: "cmd-item-hint", "{hit.snippet}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            SetupWizardModal {}
            ToastViewport {}
        }
    }
}
