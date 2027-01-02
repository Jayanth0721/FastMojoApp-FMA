use dioxus::prelude::*;

use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::icons::{Icon, IconKind};
use crate::components::logo::Logo;

const REPO_URL: &str = "https://github.com/Jayanth0721/FastMojoApp-FMA";
const ISSUES_URL: &str = "https://github.com/Jayanth0721/FastMojoApp-FMA/issues";
const RELEASES_URL: &str = "https://github.com/Jayanth0721/FastMojoApp-FMA/releases";
const LICENSE_URL: &str = "https://github.com/Jayanth0721/FastMojoApp-FMA/blob/main/LICENSE";

#[component]
pub fn About() -> Element {
    use_effect(move || {
        let _ = document::eval(
            "if (window.__fastmojo_motion) window.__fastmojo_motion.drawBlueprint('.bp-arch-svg');",
        );
    });

    rsx! {
        section { class: "tutorial-workspace",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "About" }
                    p { "Open-source file manager, media suite, and document viewer built to stay local, fast, and yours." }
                }
                div { class: "workspace-hero-actions",
                    a {
                        class: "btn-primary",
                        href: "{REPO_URL}",
                        target: "_blank",
                        rel: "noopener noreferrer",
                        Icon { kind: IconKind::Share, size: 16 }
                        span { "GitHub" }
                    }
                    a {
                        class: "btn-secondary",
                        href: "{RELEASES_URL}",
                        target: "_blank",
                        rel: "noopener noreferrer",
                        Icon { kind: IconKind::Download, size: 16 }
                        span { "Releases" }
                    }
                }
            }

            section { class: "welcome-hero",
                div { class: "welcome-hero-copy",
                    h1 { "Welcome to FastMojo" }
                    p { "A smarter way to manage your media, file & PDF studio, and local knowledge vault — 100% private and offline." }
                }
                div { class: "welcome-hero-art",
                    Logo { compact: false }
                }
            }

            // Isometric architecture diagram
            div { class: "blueprint-card",
                div { class: "blueprint-card-header",
                    div {
                        h2 { "Architecture" }
                        p { "Local playback, FFmpeg/PDF engines, and optional home-network sharing." }
                    }
                }
                BlueprintGraphic { kind: BlueprintKind::Architecture }
            }

            // App overview
            div { class: "tutorial-card",
                div { class: "tutorial-card-header",
                    div { class: "tutorial-card-icon",
                        Icon { kind: IconKind::InfoCircle, size: 20 }
                    }
                    div { class: "tutorial-card-title",
                        span { "FASTMOJOAPP" }
                        h3 { "FastMojoApp v0.9.103 · AGPL-3.0" }
                    }
                }
                div { class: "tutorial-card-body",
                    p { style: "margin: 0 0 12px; color: var(--text-secondary); line-height: 1.55;",
                        "Fast, offline-first software for the files you already own. Built as an extended file manager for Windows and Android — combining storage browsing, media playback, document viewing, format conversion, and local notes with no accounts or tracking."
                    }
                    div { class: "tutorial-feature-list",
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "What it covers: " } "File manager, Gallery, Video & Audio player, PDF & Office viewer (DOCX/PPTX/XLSX), format converter, and local Vault." }
                        }
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "Updates: " } "Delivered directly from GitHub Releases inside the app, with SHA-256 checksums and build provenance." }
                        }
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "Privacy: " } "100% local-first. Zero telemetry, zero ads, zero forced cloud sign-in." }
                        }
                    }
                }
            }

            // Open Source & License
            div { class: "tutorial-card",
                div { class: "tutorial-card-header",
                    div { class: "tutorial-card-icon",
                        Icon { kind: IconKind::Lock, size: 20 }
                    }
                    div { class: "tutorial-card-title",
                        span { "OPEN SOURCE" }
                        h3 { "License & Transparency" }
                    }
                }
                div { class: "tutorial-card-body",
                    p { style: "margin: 0 0 12px; color: var(--text-secondary); line-height: 1.55;",
                        "FastMojoApp is free and open-source software licensed under the "
                        a {
                            href: "{LICENSE_URL}",
                            target: "_blank",
                            rel: "noopener noreferrer",
                            "GNU AGPL-3.0"
                        }
                        ". You can inspect, study, modify, and redistribute the code while keeping derivatives open under the same license."
                    }
                    div { class: "tutorial-feature-list",
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "Source Code: " } "Full frontend, Android native core, desktop backend, and CI workflows are public on GitHub." }
                        }
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "Verified Builds: " } "Windows installers and signed Android APKs/AABs are compiled transparently via GitHub Actions." }
                        }
                    }
                }
            }

            // Contributing
            div { class: "tutorial-card",
                div { class: "tutorial-card-header",
                    div { class: "tutorial-card-icon",
                        Icon { kind: IconKind::Plus, size: 20 }
                    }
                    div { class: "tutorial-card-title",
                        span { "COMMUNITY" }
                        h3 { "We Welcome Your Contributions" }
                    }
                }
                div { class: "tutorial-card-body",
                    p { style: "margin: 0 0 12px; color: var(--text-secondary); line-height: 1.55;",
                        "Whether you're fixing a bug, improving mobile UI, adding docs, or suggesting an idea — every contribution helps make FastMojoApp better for everyone."
                    }
                    div { class: "tutorial-feature-list",
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span {
                                strong { "Report Bugs: " }
                                "Open an issue on "
                                a {
                                    href: "{ISSUES_URL}",
                                    target: "_blank",
                                    rel: "noopener noreferrer",
                                    "GitHub Issues"
                                }
                                " with your device, app version, and Diagnostics Log (from Settings)."
                            }
                        }
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span {
                                strong { "Submit Pull Requests: " }
                                "Fork "
                                a {
                                    href: "{REPO_URL}",
                                    target: "_blank",
                                    rel: "noopener noreferrer",
                                    "Jayanth0721/FastMojoApp-FMA"
                                }
                                ", keep changes focused, and open a PR using the repository template."
                            }
                        }
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "Suggest Features & Ideas: " } "Share workflow improvements, format requests, or accessibility feedback in Issues." }
                        }
                        div { class: "tutorial-feature-item",
                            span { class: "feature-bullet", "•" }
                            span { strong { "Support the Project: " } "Star the repository on GitHub and share FastMojoApp with anyone who prefers offline, open-source tools." }
                        }
                    }
                }
            }

            div { class: "roadmap-sticky-board", style: "margin-top: 8px;",
                div { class: "sticky-note is-tilt-left",
                    span { class: "sticky-pin", aria_hidden: "true",
                        svg {
                            view_box: "0 0 40 44",
                            width: "38",
                            height: "42",
                            ellipse { cx: "16", cy: "31", rx: "7", ry: "4.6", fill: "rgba(120, 72, 16, 0.38)" }
                            path { d: "M17.5 22 L15 30", stroke: "#7f1d1d", stroke_width: "3.2", stroke_linecap: "round" }
                            ellipse { cx: "20", cy: "20", rx: "8.8", ry: "6.4", fill: "#b91c1c" }
                            circle { cx: "23", cy: "11.5", r: "8", fill: "#ef4444" }
                            ellipse { cx: "20.2", cy: "8.2", rx: "3", ry: "1.9", transform: "rotate(-28 20.2 8.2)", fill: "#fee2e2", opacity: "0.9" }
                        }
                    }
                    div { class: "sticky-note-body",
                        span { class: "sticky-note-tag", "01 · UP NEXT" }
                        strong { class: "sticky-note-title", "PDF section improvements required" }
                        p { class: "sticky-note-text", "Polish UX, deeper interactive editing, and workflow reliability across PDF Workbench." }
                        div { class: "sticky-note-footer",
                            span { class: "sticky-note-dot", aria_hidden: "true" }
                            span { "Planned" }
                        }
                    }
                    span { class: "sticky-curl", aria_hidden: "true" }
                }
            }
        }
    }
}
