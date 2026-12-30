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
                                        width: "38",
                                        height: "42",
                                        // Pin shadow on paper
                                        ellipse { cx: "16", cy: "31", rx: "7", ry: "4.6", fill: "rgba(120, 72, 16, 0.38)" }
                                        // Pin stem
                                        path { d: "M17.5 22 L15 30", stroke: "#7f1d1d", stroke_width: "3.2", stroke_linecap: "round" }
                                        // Pin collar
                                        ellipse { cx: "20", cy: "20", rx: "8.8", ry: "6.4", fill: "#b91c1c" }
                                        // Pin head (bright glossy red)
                                        circle { cx: "23", cy: "11.5", r: "8", fill: "#ef4444" }
                                        // Specular shine
                                        ellipse { cx: "20.2", cy: "8.2", rx: "3", ry: "1.9", transform: "rotate(-28 20.2 8.2)", fill: "#fee2e2", opacity: "0.9" }
                                    }
                                }
                                div { class: "sticky-note-body",
                                    span { class: "sticky-note-tag",
                                        { format!("{:02} · UP NEXT", idx + 1) }
                                    }
                                    strong { class: "sticky-note-title", "{title}" }
                                    p { class: "sticky-note-text", "{note}" }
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
