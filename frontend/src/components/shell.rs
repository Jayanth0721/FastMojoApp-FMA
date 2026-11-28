use dioxus::prelude::*;

use crate::app::{BackendHealthState, Route, ThemeState};
use crate::components::icons::{Icon, IconKind};
use crate::components::logo::Logo;
use crate::components::toast::ToastViewport;

#[component]
pub fn AppShell() -> Element {
    let mut theme = use_context::<ThemeState>();
    let health_state = use_context::<BackendHealthState>();
    let mut menu_open = use_signal(|| false);
    let mut palette_open = use_signal(|| false);
    let mut palette_query = use_signal(String::new);
    let current_route = use_route::<Route>();
    let nav = use_navigator();
    let dark = *theme.dark.read();

    // Global Ctrl+K / Cmd+K shortcut to open Command Palette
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
                    palette_open.set(!palette_open());
                } else if cmd == "close" {
                    palette_open.set(false);
                }
            }
        });
    });

    let (status_class, status_label) = match health_state.health.read().as_ref() {
        Some(Ok(_)) => ("status-pill online", "API"),
        Some(Err(_)) => ("status-pill offline", "Offline"),
        None => ("status-pill pending", "Syncing"),
    };

    let q = palette_query.read().trim().to_lowercase();

    struct CmdEntry {
        label: &'static str,
        hint: &'static str,
        icon: IconKind,
        route: Option<Route>,
        is_theme: bool,
    }

    let commands = [
        CmdEntry { label: "Go to Overview", hint: "Quick Convert & Studio Hub", icon: IconKind::Home, route: Some(Route::Home {}), is_theme: false },
        CmdEntry { label: "Open Media Studio", hint: "1.43:1 Cinema, Audio EQ & Gallery", icon: IconKind::Media, route: Some(Route::Media {}), is_theme: false },
        CmdEntry { label: "Open Universal Converter", hint: "Batch PDF, DOCX, Images, FFmpeg", icon: IconKind::Convert, route: Some(Route::Convert {}), is_theme: false },
        CmdEntry { label: "Open Vault Notes", hint: "Markdown Split View & Graph", icon: IconKind::Vault, route: Some(Route::Vault {}), is_theme: false },
        CmdEntry { label: "Open Studio Manual", hint: "Features & Shortcuts Reference", icon: IconKind::File, route: Some(Route::Tutorial {}), is_theme: false },
        CmdEntry { label: "Open Workspace Settings", hint: "Cloud/NAS, Diagnostics & About", icon: IconKind::Settings, route: Some(Route::Settings {}), is_theme: false },
        CmdEntry {
            label: if dark { "Switch to Light Mode" } else { "Switch to Obsidian Dark Mode" },
            hint: "Appearance Theme",
            icon: if dark { IconKind::Sun } else { IconKind::Moon },
            route: None,
            is_theme: true,
        },
    ];

    rsx! {
        div {
            class: if dark { "app dark" } else { "app" },
            "data-theme": if dark { "dark" } else { "light" },

            header { class: "topbar",
                div { class: "topbar-left",
                    Link { class: "brand", to: Route::Home {},
                        Logo { compact: true }
                        span { class: "brand-title", "FastMojoApp" }
                    }

                    nav {
                        class: if menu_open() { "nav-links is-open" } else { "nav-links" },
                        aria_label: "Main navigation",
                        Link {
                            class: if matches!(current_route, Route::Home {}) { "nav-link active" } else { "nav-link" },
                            to: Route::Home {},
                            onclick: move |_| menu_open.set(false),
                            span { "Overview" }
                        }
                        Link {
                            class: if matches!(current_route, Route::Media {}) { "nav-link active" } else { "nav-link" },
                            to: Route::Media {},
                            onclick: move |_| menu_open.set(false),
                            span { "Media" }
                        }
                        Link {
                            class: if matches!(current_route, Route::Convert {}) { "nav-link active" } else { "nav-link" },
                            to: Route::Convert {},
                            onclick: move |_| menu_open.set(false),
                            span { "Converter" }
                        }
                        Link {
                            class: if matches!(current_route, Route::Vault {}) { "nav-link active" } else { "nav-link" },
                            to: Route::Vault {},
                            onclick: move |_| menu_open.set(false),
                            span { "Vault" }
                        }
                        Link {
                            class: if matches!(current_route, Route::Tutorial {}) { "nav-link active" } else { "nav-link" },
                            to: Route::Tutorial {},
                            onclick: move |_| menu_open.set(false),
                            span { "Guide" }
                        }
                    }
                }

                button {
                    class: "cmd-trigger",
                    title: "Quick Command Switcher (Ctrl+K)",
                    onclick: move |_| {
                        palette_query.set(String::new());
                        palette_open.set(true);
                    },
                    Icon { kind: IconKind::Search, size: 14 }
                    span { class: "cmd-trigger-text", "Jump to workspace or action…" }
                    kbd { class: "cmd-kbd", "Ctrl K" }
                }

                div { class: "topbar-actions",
                    Link { class: "{status_class}", to: Route::Settings {}, title: "Backend health & diagnostics",
                        span { class: "status-pill-dot" }
                        span { class: "status-pill-text", "{status_label}" }
                    }
                    Link {
                        class: if matches!(current_route, Route::Settings {}) { "icon-button active" } else { "icon-button" },
                        to: Route::Settings {},
                        title: "Settings",
                        aria_label: "Settings",
                        Icon { kind: IconKind::Settings, size: 17 }
                    }
                    button {
                        class: "theme-toggle-btn",
                        aria_label: if dark { "Switch to light theme" } else { "Switch to dark theme" },
                        title: if dark { "Light mode" } else { "Dark mode" },
                        onclick: move |_| theme.dark.set(!dark),
                        if dark {
                            Icon { kind: IconKind::Sun, size: 16 }
                        } else {
                            Icon { kind: IconKind::Moon, size: 16 }
                        }
                    }
                    button {
                        class: "icon-button menu-button",
                        aria_label: "Toggle navigation",
                        aria_expanded: menu_open(),
                        onclick: move |_| menu_open.set(!menu_open()),
                        if menu_open() {
                            Icon { kind: IconKind::Close, size: 18 }
                        } else {
                            Icon { kind: IconKind::Menu, size: 18 }
                        }
                    }
                }
            }

            main { class: "main-content",
                Outlet::<Route> {}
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
                                placeholder: "Type a workspace or command…",
                                autofocus: true,
                                value: "{palette_query}",
                                oninput: move |e| palette_query.set(e.value()),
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
                                        rsx! {
                                            button {
                                                key: "{cmd.label}",
                                                class: "cmd-item",
                                                onclick: move |_| {
                                                    if is_theme {
                                                        theme.dark.set(!dark);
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
                        }
                    }
                }
            }

            ToastViewport {}

            footer { class: "footer",
                div { class: "footer-content",
                    span { class: "footer-brand", "FastMojoApp v3.2" }
                    span { class: "footer-status", "100% On-Device Private Processing" }
                }
            }
        }
    }
}
