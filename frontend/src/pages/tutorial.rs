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
            let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.drawBlueprint('.bp-arch-svg');");
        }
    });

    rsx! {
        section { class: "tutorial-workspace",
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    h1 { "Studio Guide & Shortcuts" }
                    p { "Quick reference for 1.43:1 cinema controls, File & PDF Studio workflows, Cloud/NAS sync, and keyboard shortcuts." }
                }
                div { class: "workspace-hero-actions",
                    Link {
                        class: "btn-primary",
                        to: Route::Media {},
                        Icon { kind: IconKind::Media, size: 16 }
                        span { "Media Library" }
                    }
                    Link {
                        class: "btn-secondary",
                        to: Route::Convert {},
                        Icon { kind: IconKind::Convert, size: 16 }
                        span { "File & PDF Studio" }
                    }
                }
            }

            // Quick Category Filter Pills
            div { class: "tutorial-nav-pills",
                button {
                    class: if active_tab() == TutorialTab::All { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::All),
                    "All Sections"
                }
                button {
                    class: if active_tab() == TutorialTab::SyncComparison { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::SyncComparison),
                    "⚡ Local Play vs. Server Sync"
                }
                button {
                    class: if active_tab() == TutorialTab::MediaPlayer { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::MediaPlayer),
                    "🎬 1.43:1 IMAX & Media Player"
                }
                button {
                    class: if active_tab() == TutorialTab::Shortcuts { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::Shortcuts),
                    "⌨️ Keyboard Shortcuts"
                }
                button {
                    class: if active_tab() == TutorialTab::Converter { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::Converter),
                    "📄 File & PDF Studio"
                }
                button {
                    class: if active_tab() == TutorialTab::Vault { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::Vault),
                    "📝 Markdown Vault Notes"
                }
                button {
                    class: if active_tab() == TutorialTab::About { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                    onclick: move |_| active_tab.set(TutorialTab::About),
                    "ℹ️ About FastMojoApp"
                }
            }

            // Isometric System Architecture Blueprint
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::About {
                div { class: "blueprint-card",
                    div { class: "blueprint-card-header",
                        div {
                            h2 { "System Architecture Schematic" }
                            p { "Local-first pipeline connecting zero-copy 1.43:1 playback, FFmpeg/PDF studio engines, and Markdown + NAS sync." }
                        }
                        span { class: "blueprint-card-badge", "LOCAL ENGINE · REV 3.1" }
                    }
                    BlueprintGraphic { kind: BlueprintKind::Architecture }
                }
            }

            // SECTION 1: Local Direct Play vs. Server Sync
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::SyncComparison {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Refresh, size: 24 }
                        }
                        div { class: "tutorial-card-title",
                            span { "STORAGE & STREAMING ARCHITECTURE" }
                            h3 { "Local Direct Play vs. Server Sync: What Does Server Sync Do?" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p {
                            "FastMojoApp provides two distinct ways to handle media files on your device: "
                            strong { "Direct Local Play (0 Upload)" }
                            " and "
                            strong { "Server Sync (Network Storage)" }
                            ". Understanding how each works ensures optimal performance for everything from 50GB 4K movies to family photos."
                        }

                        div { class: "tutorial-grid", style: "margin-top: 18px;",
                            div { class: "tutorial-card", style: "background: var(--bg-surface); border: 1.5px solid var(--accent-emerald);",
                                div { class: "tutorial-card-header",
                                    span { class: "local-file-tag", "RECOMMENDED FOR MOVIES" }
                                    h4 { "⚡ Direct Local Play (0 Upload)" }
                                }
                                p { "Plays media straight from your computer's hard drive or SSD via browser native Object URLs." }
                                div { class: "tutorial-feature-list",
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Zero Upload Latency: " } "Starts playing immediately with 0 bytes sent over the network." }
                                    }
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Zero Memory Bloat: " } "Does not read gigabyte files into browser RAM; streams smoothly from storage." }
                                    }
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Full GPU Acceleration: " } "Direct hardware video decoding for 4K / 8K MKV, MP4, and WebM." }
                                    }
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "No Duplicate Files: " } "Doesn't waste disk space copying files that already exist on your PC." }
                                    }
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface); border: 1.5px solid var(--primary);",
                                div { class: "tutorial-card-header",
                                    span { class: "server-file-tag", "FOR LAN SHARING & BACKEND ACCESS" }
                                    h4 {
                                        Icon { kind: IconKind::Server, size: 18 }
                                        span { " Server Sync (Shared Backend Storage)" }
                                    }
                                }
                                p { "Uploads and saves a persistent copy of your file inside the backend's " code { "uploads/" } " folder." }
                                div { class: "tutorial-feature-list",
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Local Network (LAN) Sharing: " } "Once uploaded, any phone, tablet, laptop, or Smart TV on your home Wi-Fi can stream the file via the FastAPI server." }
                                    }
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Server ffprobe Metadata: " } "The backend server scans the file to calculate exact audio/video bitrates, dimensions, and duration." }
                                    }
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Persistent Server Library: " } "Files remain available in the library across restarts and different browsers." }
                                    }
                                    div { class: "tutorial-feature-item",
                                        span { class: "feature-bullet", "✓" }
                                        span { strong { "Instant Cancel Button: " } "If you start an upload by mistake, click \"Cancel Upload\" to stop transmission immediately." }
                                    }
                                }
                            }
                        }

                        // Comparison Matrix
                        div { class: "comparison-box", style: "margin-top: 24px;",
                            table { class: "comparison-table",
                                thead {
                                    tr {
                                        th { "Feature / Attribute" }
                                        th { "⚡ Direct Local Play" }
                                        th {
                                            Icon { kind: IconKind::Server, size: 15 }
                                            span { " Server Sync" }
                                        }
                                    }
                                }
                                tbody {
                                    tr {
                                        td { strong { "Upload Required?" } }
                                        td { "❌ None (0 Upload, Instant)" }
                                        td { "✔️ Yes (Transfers to uploads/ folder)" }
                                    }
                                    tr {
                                        td { strong { "Ideal File Sizes" } }
                                        td { "Any size (100MB to 50GB+ 4K movies)" }
                                        td { "Small to medium files (clips, music, photos)" }
                                    }
                                    tr {
                                        td { strong { "Available on other LAN devices?" } }
                                        td { "Current device only" }
                                        td { "✔️ Yes, accessible across Wi-Fi / LAN" }
                                    }
                                    tr {
                                        td { strong { "Can be cancelled?" } }
                                        td { "Not applicable (instant)" }
                                        td { "✔️ Yes, prominent Cancel button" }
                                    }
                                    tr {
                                        td { strong { "Hardware Acceleration" } }
                                        td { "✔️ Full GPU hardware decode" }
                                        td { "✔️ Full GPU hardware decode" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // SECTION 2: VLC & MX Player Features
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::MediaPlayer {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Media, size: 24 }
                        }
                        div { class: "tutorial-card-title",
                            span { "CINEMA PLAYBACK ENGINE" }
                            h3 { "Hardware Video & Audio Features" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        div { class: "tutorial-grid",
                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "🔊 200% Audio Super-Boost" }
                                p {
                                    "Standard web and operating system volume caps at 100%. For movies with quiet audio or whispering dialogue, FastMojoApp uses a "
                                    strong { "Web Audio API GainNode" }
                                    " to boost audio output up to "
                                    strong { "200%" }
                                    " without clipping or hardware distortion."
                                }
                                span { class: "local-file-tag", "Shortcut: Up / Down arrow keys" }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "🎛️ 5-Band Equalizer & Vocal Presets" }
                                p {
                                    "Fine-tune audio with 5 frequency bands: "
                                    strong { "60 Hz (Sub-Bass), 250 Hz (Low-Mid), 1 kHz (Mid / Vocals), 4 kHz (Presence), 12 kHz (Treble)" }
                                    ". Choose from one-click presets like "
                                    strong { "Vocal Clarity" }
                                    " (boosts movie dialogue), "
                                    strong { "Bass Boost" }
                                    ", and "
                                    strong { "Cinema Theatre" }
                                    "."
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "⏱️ Audio Lip-Sync Delay Adjustment" }
                                p {
                                    "If you are watching a movie where the audio track doesn't match the actor's lips, open the Audio & EQ drawer to adjust the audio delay in real-time ("
                                    strong { "±50ms or ±250ms" }
                                    ") powered by a Web Audio "
                                    code { "DelayNode" }
                                    "."
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "💬 Subtitle Loader & Synchronization" }
                                p {
                                    "Load external "
                                    strong { ".srt or .vtt" }
                                    " subtitle files directly from your computer. If subtitles appear too early or too late, use the Subtitle Offset buttons ("
                                    strong { "±100ms or ±500ms" }
                                    ") to sync cues perfectly. You can also customize font size from 16px to 36px."
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "🔒 Screen Lock (Kid Lock / Controls Lock)" }
                                p {
                                    "Press "
                                    strong { "K" }
                                    " or click the "
                                    strong { "Lock" }
                                    " button on the player header. All controls, seeker bars, and buttons are hidden, and clicks on the video are ignored to prevent accidental pauses or skips. Tap "
                                    strong { "Screen Locked • Click to Unlock" }
                                    " to restore controls."
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "⚙️ Decoder Modes: [HW] [HW+] [SW]" }
                                p {
                                    strong { "HW: " } "Direct GPU hardware decoding for maximum smoothness and battery life. "
                                    br {}
                                    strong { "HW+: " } "Enhanced hardware rendering with dynamic contrast and saturation shaders for richer color. "
                                    br {}
                                    strong { "SW: " } "Software compatibility renderer."
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "📸 Frame Screenshot (Snapshot)" }
                                p {
                                    "Press "
                                    strong { "S" }
                                    " or click Snapshot. It draws the current video frame at native resolution onto an HTML5 canvas and downloads a high-quality PNG instantly."
                                }
                            }

                            div { class: "tutorial-card", style: "background: var(--bg-surface);",
                                h4 { "📐 Aspect Ratio & Screen Rotation" }
                                p {
                                    "Cycle between "
                                    strong { "Fit (Contain), Fill (Cover), 16:9, 4:3, and 21:9 Ultrawide" }
                                    ". Rotate videos recorded sideways with "
                                    strong { "⟳ 90° (R)" }
                                    ", or flip mirrored content with "
                                    strong { "⇄ Mirror" }
                                    "."
                                }
                            }
                        }
                    }
                }
            }

            // SECTION 3: Keyboard Shortcuts
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::Shortcuts {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Settings, size: 24 }
                        }
                        div { class: "tutorial-card-title",
                            span { "EFFICIENCY & PRODUCTIVITY" }
                            h3 { "Complete Keyboard Shortcuts Reference" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p { "FastMojoApp is designed for power users with standard VLC and desktop-grade hotkeys:" }

                        div { class: "shortcuts-catalog-grid", style: "margin-top: 16px;",
                            div { class: "shortcut-category-card",
                                h4 { "🎬 Playback & Seeking" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "Space" } } td { "Play / Pause playback" } }
                                        tr { td { kbd { "←" } " / " kbd { "→" } } td { "Seek backward / forward 5s" } }
                                        tr { td { kbd { "J" } " / " kbd { "L" } } td { "Seek backward / forward 10s" } }
                                        tr { td { kbd { "0" } "–" kbd { "9" } } td { "Jump to 0% through 90% of video" } }
                                    }
                                }
                            }

                            div { class: "shortcut-category-card",
                                h4 { "🔊 Audio & Volume" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "↑" } } td { "Increase Volume +10% (up to 200%)" } }
                                        tr { td { kbd { "↓" } } td { "Decrease Volume -10%" } }
                                        tr { td { kbd { "M" } } td { "Toggle Mute / Unmute" } }
                                        tr { td { kbd { "A" } } td { "Cycle Aspect Ratio" } }
                                    }
                                }
                            }

                            div { class: "shortcut-category-card",
                                h4 { "🖥️ Display & Theater Controls" }
                                table { class: "shortcuts-table",
                                    tbody {
                                        tr { td { kbd { "F" } } td { "Toggle Cinema Fullscreen" } }
                                        tr { td { kbd { "K" } } td { "Toggle Screen Lock (Kid Lock)" } }
                                        tr { td { kbd { "S" } } td { "Take Instant Frame Snapshot (PNG)" } }
                                        tr { td { kbd { "N" } } td { "Toggle Night Mode Eye Comfort" } }
                                        tr { td { kbd { "R" } } td { "Rotate Screen 90° clockwise" } }
                                        tr { td { kbd { "Esc" } } td { "Close Player or open panels" } }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // SECTION 4: Filee Multi-Format Batch Converter
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::Converter {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Convert, size: 24 }
                        }
                        div { class: "tutorial-card-title",
                            span { "FILEE-STYLE BATCH ENGINE" }
                            h3 { "File & PDF Studio — Batch Converter & Presets" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p {
                            "Inspired by "
                            strong { "filee.sh (KnifeLemon/Filee)" }
                            ", FastMojoApp 3.2 lets you drop multiple files simultaneously into an interactive batch conversion queue with one-click presets and advanced tuning:"
                        }
                        div { class: "tutorial-feature-list", style: "margin-top: 14px;",
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Multi-File Batch Queue: " } "Drop multiple documents, images, audio, video, or data files at once. Each item has its own format pills and live status badge." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "1-Click Presets Toolbar: " } "Filter presets by category (Documents, Images, Audio/Video, Data) and click once to apply across all matching files in the queue." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "FFmpeg 8.0 Audio Extraction & GIF: " } "Extract MP3, WAV, AAC, FLAC, or OGG tracks from MP4/MKV/MOV videos, or create 10fps animated GIFs." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Spreadsheet Engine (xlsxwriter): " } "Convert CSV tables directly into styled Excel (.xlsx) workbooks or structured JSON arrays." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Quality, Scaling & Bitrate Tuning: " } "Fine-tune image compression (30%-100%), image dimensions (100%, 75%, 50%, 25%), and audio bitrates (128k, 192k, 320k)." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "1-Click Batch ZIP Download: " } "Export all converted files in your history or current batch as a single compressed ZIP archive." }
                            }
                        }
                    }
                }
            }

            // SECTION 5: Markdown Vault Notes
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::Vault {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::Vault, size: 24 }
                        }
                        div { class: "tutorial-card-title",
                            span { "KNOWLEDGE MANAGEMENT" }
                            h3 { "Markdown Vault & Inter-Note Wiki-Links" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p {
                            "FastMojoApp's Vault gives you an Obsidian-grade personal wiki. Use "
                            code { "[[Note Name]]" }
                            " syntax to link notes together. Split-pane editing lets you write in GitHub-flavored Markdown on the left while previewing formatted text, tasks, and code syntax on the right."
                        }
                    }
                }
            }

            // SECTION 6: About FastMojoApp Suite
            if active_tab() == TutorialTab::All || active_tab() == TutorialTab::About {
                div { class: "tutorial-card",
                    div { class: "tutorial-card-header",
                        div { class: "tutorial-card-icon",
                            Icon { kind: IconKind::InfoCircle, size: 24 }
                        }
                        div { class: "tutorial-card-title",
                            span { "ABOUT FASTMOJOAPP" }
                            h3 { "Version 3.2.0 (Filee & IMAX Edition) • Architecture & Privacy" }
                        }
                    }
                    div { class: "tutorial-card-body",
                        p {
                            strong { "FastMojoApp" }
                            " is an ultra-fast, local-first desktop and web productivity application engineered with a zero-compromise privacy model. Every video is streamed via direct kernel GPU pipelines, every document and media file is converted offline, and all notes remain safely stored on your local disk or personal home server."
                        }
                        div { class: "tutorial-feature-list", style: "margin-top: 14px;",
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Frontend Architecture: " } "Dioxus 0.6 compiled to WebAssembly (Rust), styled with Solar Outline iconography and modern high-contrast design tokens." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Backend Architecture: " } "FastAPI asynchronous micro-framework running in Python 3.12 with path-traversal security guards." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "Desktop Shell: " } "Native PyWebView hardware-accelerated desktop window with 1-click double-clickable launchers (launch_desktop.bat)." }
                            }
                            div { class: "tutorial-feature-item",
                                span { class: "feature-bullet", "•" }
                                span { strong { "100% Privacy Guarantee: " } "No third-party trackers, no cloud analytics, no forced logins. Your files never leave your control." }
                            }
                        }
                    }
                }
            }
        }
    }
}
