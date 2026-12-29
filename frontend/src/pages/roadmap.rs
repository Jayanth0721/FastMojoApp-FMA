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
                }

                section { class: "roadmap-section",
                    div { class: "roadmap-section-head",
                        h2 { "Future Work" }
                        span { class: "roadmap-count", "{future_items.len()} open" }
                    }
                    div { class: "roadmap-sticky-board",
                        for (idx, (title, note)) in future_items.iter().enumerate() {
                            div {
                                key: "sticky-{idx}",
                                class: if idx % 2 == 0 { "sticky-note is-tilt-left" } else { "sticky-note is-tilt-right" },
                                // Glossy red pushpin with soft paper shadow
                                span { class: "sticky-pin", aria_hidden: "true",
                                    svg {
                                        view_box: "0 0 40 44",
                                        width: "34",
                                        height: "36",
                                        // Pin shadow on paper
                                        ellipse { cx: "16", cy: "31", rx: "6.5", ry: "4.5", fill: "rgba(120, 72, 16, 0.36)" }
                                        // Pin stem
                                        path { d: "M17.5 22 L15 30", stroke: "#8f1d1d", stroke_width: "3", stroke_linecap: "round" }
                                        // Pin collar
                                        ellipse { cx: "20", cy: "20", rx: "8.5", ry: "6.2", fill: "#b91c1c" }
                                        // Pin head (bright red)
                                        circle { cx: "23", cy: "11.5", r: "7.8", fill: "#ef4444" }
                                        // Specular shine
                                        ellipse { cx: "20.5", cy: "8.5", rx: "2.8", ry: "1.8", transform: "rotate(-28 20.5 8.5)", fill: "#fecaca", opacity: "0.85" }
                                    }
                                }
                                div { class: "sticky-note-body",
                                    strong { class: "sticky-note-title", "{title}" }
                                    p { class: "sticky-note-text", "{note}" }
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
