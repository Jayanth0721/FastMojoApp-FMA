use dioxus::prelude::*;

use crate::app::Route;
use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::icons::{Icon, IconKind};

#[derive(Clone, Copy, PartialEq)]
enum TutorialTab {
    All,
    SyncComparison,
    MediaPlayer,
    Converter,
    Shortcuts,
    Vault,
    About,
}

#[component]
pub fn Tutorial() -> Element {
    let mut active_tab = use_signal(|| TutorialTab::All);

    use_effect(move || {
        let tab = active_tab();
        if matches!(tab, TutorialTab::All | TutorialTab::About) {
            let _ = document::eval(
                "if (window.__fastmojo_motion) window.__fastmojo_motion.drawBlueprint('.bp-arch-svg');",
            );
        }
    });

    rsx! {
        section { class: "tutorial-workspace",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "Guide" }
                    p { "Reference for media playback, casting, file conversion, notes, and shortcuts." }
                }
                div { class: "workspace-hero-actions",
                    Link {
                        class: "btn-primary",
                        to: Route::Media {},
                        Icon { kind: IconKind::Media, size: 16 }
                        span { "Media" }
                    }
                    Link {
                        class: "btn-secondary",
                        to: Route::Convert {},
                        Icon { kind: IconKind::Convert, size: 16 }
                        span { "Converter" }
                    }
                }
            }

            div { class: "tutorial-nav-pills",
                button {
                    class: if active_tab() == TutorialTab::All { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::All),
                    "All"
                }
                button {
                    class: if active_tab() == TutorialTab::SyncComparison { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::SyncComparison),
                    "Local vs. Server"
                }
                button {
                    class: if active_tab() == TutorialTab::MediaPlayer { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::MediaPlayer),
                    "Media Player"
                }
                button {
                    class: if active_tab() == TutorialTab::Shortcuts { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::Shortcuts),
                    "Shortcuts"
                }
                button {
                    class: if active_tab() == TutorialTab::Converter { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::Converter),
                    "File & PDF"
                }
                button {
                    class: if active_tab() == TutorialTab::Vault { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::Vault),
                    "Vault"
                }
                button {
                    class: if active_tab() == TutorialTab::About { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::About),
                    "About"
                }
            }

            // Isometric architecture diagram (preserved as requested)
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::About {
                div { class: "blueprint-card",
                    div { class: "blueprint-card-header",
                        div {
                            h2 { "Architecture" }
                            p { "Local playback, FFmpeg/PDF engines, and optional home-network sharing." }
                        }
                    }
                    BlueprintGraphic { kind: BlueprintKind::Architecture }
                }
            }

            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::SyncComparison {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Refresh, size: 20 }
                        }
                        div { class: "tutorial-card-title",
                            span { "STORAGE" }
                            h3 { "Local Play vs. Server Sync" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p { "Choose local playback for speed on this device, or upload to the server folder when sharing over Wi-Fi." }
                        div { class: "comparison-box", style: "margin-top: 14px;",
                            table { class: "comparison-table",
                                thead {
                                    tr {
                                        th { "Property" }
                                        th { "Local Play" }
                                        th { "Server Sync" }
                                    }
                                }
                                tbody {
                                    tr {
                                        td { strong { "Upload" } }
                                        td { "None — opens from disk" }
                                        td { "Copied to uploads/ folder" }
                                    }
                                    tr {
                                        td { strong { "Best for" } }
                                        td { "Large movies and personal libraries" }
                                        td { "Files shared over local Wi-Fi" }
                                    }
                                    tr {
                                        td { strong { "LAN access" } }
                                        td { "This device only" }
                                        td { "Any phone, laptop, or TV on Wi-Fi" }
                                    }
                                    tr {
                                        td { strong { "Audio / Subtitle probing" } }
                                        td { "Available via Play Local & Folders" }
                                        td { "Available automatically via ffprobe" }
                                    }
                                    tr {
                                        td { strong { "Cancel upload" } }
                                        td { "Not needed" }
                                        td { "Yes" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::MediaPlayer {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Media, size: 20 }
                        }
                        div { class: "tutorial-card-title",
                            span { "PLAYBACK" }
                            h3 { "Media Player" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        div { class: "tutorial-grid",
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "Audio Track Dropdown" }
                                p { "Pick any built-in track (DTS, Dolby Atmos / E-AC3, AC3, TrueHD, AAC, FLAC, OPUS) directly from the Audio & EQ panel." }
                            }
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "Volume Boost & 5-Band EQ" }
                                p { "Boost quiet tracks up to 200%, adjust 60 Hz – 12 kHz bands, or shift lip-sync delay by ±50ms / ±250ms." }
                            }
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "Subtitles" }
                                p { "Load external .srt/.vtt/.ass files or pick embedded tracks. Transparent background by default, raised above bottom controls." }
                            }
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "Aspect Ratio Preview" }
                                p { "Click the aspect ratio chip (Fit, Fill, 1.43:1, 1.90:1, 16:9, 4:3, 21:9) to preview frames side-by-side and apply." }
                            }
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "Cast vs. Movie Party" }
                                p { "Use Cast to send directly to a nearby display on Wi-Fi without QR login. Use Movie Party when sharing with QR or 6-digit OTP sync." }
                            }
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "Screen Lock & Snapshot" }
                                p { "Press K to lock controls against accidental taps. Press S to save the current video frame as a PNG." }
                            }
                        }
                    }
                }
            }

            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::Shortcuts {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Settings, size: 20 }
                        }
                        div { class: "tutorial-card-title",
                            span { "CONTROLS" }
                            h3 { class: "controls-desktop-only", "Keyboard Shortcuts" }
                            h3 { class: "controls-mobile-only", "Touch & Gesture Controls" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        div { class: "shortcuts-catalog-grid controls-desktop-only",
                            div { class: "shortcut-category-card",
                                h4 { "Playback" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "Space" } } td { "Play / Pause" } }
                                        tr { td { kbd { "←" } " / " kbd { "→" } } td { "Seek ±5s" } }
                                        tr { td { kbd { "J" } " / " kbd { "L" } } td { "Seek ±10s" } }
                                        tr { td { kbd { "0" } "–" kbd { "9" } } td { "Jump to 0% – 90%" } }
                                    }
                                }
                            }
                            div { class: "shortcut-category-card",
                                h4 { "Audio" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "↑" } " / " kbd { "↓" } } td { "Volume ±10% (up to 200%)" } }
                                        tr { td { kbd { "M" } } td { "Mute / Unmute" } }
                                        tr { td { kbd { "A" } } td { "Open Aspect Ratio" } }
                                    }
                                }
                            }
                            div { class: "shortcut-category-card",
                                h4 { "Display" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "F" } } td { "Fullscreen" } }
                                        tr { td { kbd { "K" } } td { "Lock Controls" } }
                                        tr { td { kbd { "S" } } td { "Save Snapshot" } }
                                        tr { td { kbd { "R" } } td { "Rotate 90°" } }
                                        tr { td { kbd { "N" } } td { "Night Mode" } }
                                        tr { td { kbd { "Esc" } } td { "Close panel / player" } }
                                    }
                                }
                            }
                        }
                        div { class: "shortcuts-catalog-grid controls-mobile-only",
                            div { class: "shortcut-category-card",
                                h4 { "Gallery & Media" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "Tap" } } td { "Open photo, GIF, video, or track" } }
                                        tr { td { kbd { "Swipe ←" } } td { "Next photo or video" } }
                                        tr { td { kbd { "Swipe →" } } td { "Previous photo or video" } }
                                        tr { td { kbd { "Lens" } } td { "Open photo in Google Lens" } }
                                        tr { td { kbd { "Share" } } td { "Send via WhatsApp or other apps" } }
                                    }
                                }
                            }
                            div { class: "shortcut-category-card",
                                h4 { "Documents" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "Tap" } } td { "Open PDF, DOCX, XLSX, PPTX, or CSV" } }
                                        tr { td { kbd { "Search" } } td { "Find text inside the file" } }
                                        tr { td { kbd { "⋮ Menu" } } td { "Zoom, Open with app, Download, Info" } }
                                    }
                                }
                            }
                            div { class: "shortcut-category-card",
                                h4 { "File Manager" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "Tap" } } td { "Open folder directly" } }
                                        tr { td { kbd { "← Back" } } td { "Return to parent folder or Home" } }
                                        tr { td { kbd { "Shelf" } } td { "Batch Copy, Move, ZIP, or Convert" } }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::Converter {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Convert, size: 20 }
                        }
                        div { class: "tutorial-card-title",
                            span { "CONVERTER & PDF" }
                            h3 { "File & PDF Studio" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        div { class: "tutorial-feature-list",
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Batch queue: " } "Drop multiple documents, images, audio, video, or data files and convert in one pass." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Media & audio: " } "Convert video/audio formats, extract MP3/AAC/FLAC/WAV/OGG, or create GIFs with FFmpeg." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "PDF workbench: " } "Organize pages, merge, watermark, sign, redact, lock/unlock, and run offline OCR." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Data & archives: " } "Convert CSV/XLSX/JSON/YAML/TOML/XML and export batches as a single ZIP." }
                            }
                        }
                    }
                }
            }

            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::Vault {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Vault, size: 20 }
                        }
                        div { class: "tutorial-card-title",
                            span { "NOTES" }
                            h3 { "Vault" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p {
                            "Local Markdown ("
                            code { ".md" }
                            ") and plain text ("
                            code { ".txt" }
                            ") workspace with live split preview, quick pinned notes, and "
                            code { "[[wikilinks]]" }
                            " connecting related notes in the graph view."
                        }
                    }
                }
            }

            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::About {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::InfoCircle, size: 20 }
                        }
                        div { class: "tutorial-card-title",
                            span { "ABOUT" }
                            h3 { "FastMojoApp v0.9.25 · AGPL-3.0" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p { style: "margin: 0 0 12px; color: var(--text-secondary); line-height: 1.55;",
                            "Fast, offline software for the files you already own. Built to browse storage, play media, view and convert documents, and keep notes locally — with no accounts or tracking."
                        }
                        div { class: "tutorial-feature-list",
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "What it covers: " } "File manager, Gallery, Video & Audio player, PDF & document viewer, converter, and notes vault." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "How it runs: " } "Rust & Dioxus UI with native Android core-rs and FastAPI desktop backend." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Updates: " } "Direct from GitHub Releases inside the app, verified before install." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span {
                                    strong { "Open Source: " }
                                    "Find the source code on "
                                    a {
                                        href: "https://github.com/Jayanth0721/FastMojoApp-FMA",
                                        target: "_blank",
                                        rel: "noopener noreferrer",
                                        "GitHub"
                                    }
                                    " — we welcome your contributions, bug reports, and ideas."
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
