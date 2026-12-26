use dioxus::prelude::*;

#[component]
pub fn Roadmap() -> Element {
    let future_items = [
        (
            "PDF section improvements required",
            "Polish UX, deeper interactive editing, and workflow reliability across PDF Workbench.",
        ),
    ];

    let covered_items = [
        (
            "Full Document Properties Inspector",
            "PDF version, creator/producer, tagged flag, form fields, OCG layers, attachments, 8-flag permissions matrix, and embedded font status.",
        ),
        (
            "Interactive OCG Layers & Embedded Attachments",
            "Toggle PDF optional content layers with live page re-render; open and extract embedded attachments.",
        ),
        (
            "Named Undo/Redo History",
            "Human-readable step labels (Move, Rotate, Duplicate, Remove) that persist across saves.",
        ),
        (
            "Lossless PDF Combine Preservation",
            "Nest source bookmarks under parent filenames while preserving links, annotations, form widgets, and attachments.",
        ),
        (
            "Reading Layouts & Deep Navigation",
            "Single (1P), Two-Up Facing (2P), and Continuous (All) layouts, bookmark search, PDF page labels, and 50–150% thumbnail zoom.",
        ),
        (
            "Atomic Save, Dirty-Tab Dot & Autosave",
            "Temp-file atomic PDF writes, unsaved indicator dot, and metadata-only local recovery snapshots.",
        ),
        (
            "XFDF Annotation Export & Import",
            "Roundtrip PDF comments and markup annotations with Adobe XFDF XML and reply-thread metadata.",
        ),
        (
            "OCR Pre-Cleanup & Confidence Scoring",
            "EXIF auto-rotate, denoise, optional binarization, and heuristic suspect-word review flags.",
        ),
        (
            "Accessibility (a11y), Preflight & XFA Audit",
            "Check tags, language, metadata title, unembedded fonts, low-DPI images, mixed orientations, and XFA forms.",
        ),
        (
            "Convert Reliability & Truth-in-Advertising",
            "Accurate /api/convert/formats matrix, cancelled-job output cleanup, 3× poll retries, and timeout auto-cancel.",
        ),
    ];

    rsx! {
        div { class: "roadmap-page",
            article { class: "roadmap-paper",
                header { class: "roadmap-paper-header",
                    div {
                        span { class: "roadmap-eyebrow", "FUTURE WORK & SUPPORT" }
                        h1 { class: "roadmap-title", "FastMojoApp Roadmap" }
                        p { class: "roadmap-subtitle",
                            "A simple white-paper checklist tracking upcoming improvements and features already shipped."
                        }
                    }
                    span { class: "roadmap-version-pill", "v0.9.09" }
                }

                section { class: "roadmap-section",
                    div { class: "roadmap-section-head",
                        h2 { "Future Work" }
                        span { class: "roadmap-count", "{future_items.len()} open" }
                    }
                    ul { class: "roadmap-checklist",
                        for (title, note) in future_items {
                            li { class: "roadmap-item is-open",
                                span { class: "roadmap-box", aria_hidden: "true", "" }
                                div { class: "roadmap-item-body",
                                    strong { "{title}" }
                                    span { "{note}" }
                                }
                            }
                        }
                    }
                }

                div { class: "roadmap-rule" }

                section { class: "roadmap-section",
                    div { class: "roadmap-section-head",
                        h2 { "Covered" }
                        span { class: "roadmap-count is-done", "{covered_items.len()} completed" }
                    }
                    ul { class: "roadmap-checklist",
                        for (title, note) in covered_items {
                            li { class: "roadmap-item is-done",
                                span { class: "roadmap-tick", aria_hidden: "true", "✓" }
                                div { class: "roadmap-item-body",
                                    strong { "{title}" }
                                    span { "{note}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
