use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BlueprintKind {
    Architecture,
    DropStack,
    MediaStream,
    StorageTree,
}

#[component]
pub fn BlueprintGraphic(
    kind: BlueprintKind,
    #[props(default = String::new())] class: String,
) -> Element {
    let base_class = match kind {
        BlueprintKind::Architecture => "blueprint-svg bp-arch-svg",
        BlueprintKind::DropStack => "blueprint-svg bp-drop-svg",
        BlueprintKind::MediaStream => "blueprint-svg bp-media-svg",
        BlueprintKind::StorageTree => "blueprint-svg bp-tree-svg",
    };
    let full_class = if class.is_empty() {
        base_class.to_string()
    } else {
        format!("{base_class} {class}")
    };

    match kind {
        BlueprintKind::Architecture => rsx! {
            svg {
                class: "{full_class}",
                view_box: "0 0 760 250",
                fill: "none",
                "aria-hidden": "true",
                defs {
                    pattern {
                        id: "bp-arch-minor",
                        width: "16",
                        height: "16",
                        pattern_units: "userSpaceOnUse",
                        path { d: "M 16 0 L 0 0 0 16", class: "bp-grid-minor" }
                    }
                    pattern {
                        id: "bp-arch-major",
                        width: "64",
                        height: "64",
                        pattern_units: "userSpaceOnUse",
                        rect { width: "64", height: "64", fill: "url(#bp-arch-minor)" }
                        path { d: "M 64 0 L 0 0 0 64", class: "bp-grid-major" }
                    }
                    marker {
                        id: "bp-arrow",
                        view_box: "0 0 10 10",
                        ref_x: "8",
                        ref_y: "5",
                        marker_width: "6",
                        marker_height: "6",
                        orient: "auto-start-reverse",
                        path { d: "M 1 1.5 L 8.5 5 L 1 8.5 Z", class: "bp-arrow-head" }
                    }
                }

                // Drafting background + hairline frame + calibration ticks
                rect { x: "8", y: "8", width: "744", height: "234", rx: "8", fill: "url(#bp-arch-major)", class: "bp-frame" }
                path {
                    d: "M 20 8 V 14 M 120 8 V 13 M 240 8 V 13 M 380 8 V 16 M 520 8 V 13 M 640 8 V 13 M 740 8 V 14 M 20 242 V 236 M 380 242 V 234 M 740 242 V 236 M 8 45 H 13 M 8 125 H 16 M 8 205 H 13 M 752 45 H 747 M 752 125 H 744 M 752 205 H 747",
                    class: "bp-tick"
                }

                // Dimension & top spec readouts
                line { x1: "54", y1: "30", x2: "206", y2: "30", class: "bp-dim" }
                line { x1: "54", y1: "25", x2: "54", y2: "35", class: "bp-tick" }
                line { x1: "206", y1: "25", x2: "206", y2: "35", class: "bp-tick" }
                text { x: "130", y: "25", class: "bp-label", "text-anchor": "middle", "1.43:1 DIRECT" }

                line { x1: "302", y1: "30", x2: "458", y2: "30", class: "bp-dim" }
                line { x1: "302", y1: "25", x2: "302", y2: "35", class: "bp-tick" }
                line { x1: "458", y1: "25", x2: "458", y2: "35", class: "bp-tick" }
                text { x: "380", y: "25", class: "bp-label", "text-anchor": "middle", "LOCAL ENGINE" }

                line { x1: "554", y1: "30", x2: "706", y2: "30", class: "bp-dim" }
                line { x1: "554", y1: "25", x2: "554", y2: "35", class: "bp-tick" }
                line { x1: "706", y1: "25", x2: "706", y2: "35", class: "bp-tick" }
                text { x: "630", y: "25", class: "bp-label", "text-anchor": "middle", "VAULT + NAS" }

                // Flow connectors (animated with drawBlueprint)
                path {
                    d: "M 198 118 H 250 L 262 104 H 294",
                    class: "bp-flow-line",
                    marker_end: "url(#bp-arrow)"
                }
                path {
                    d: "M 466 104 H 500 L 512 118 H 554",
                    class: "bp-flow-line",
                    marker_end: "url(#bp-arrow)"
                }
                path {
                    d: "M 198 148 H 554",
                    class: "bp-dash"
                }

                // STATION 01: Isometric Direct Media Frame
                g { class: "bp-node",
                    // Isometric slab base
                    polygon { points: "130,174 198,144 130,114 62,144", class: "bp-fill-surface bp-stroke" }
                    polygon { points: "62,144 130,174 130,184 62,154", class: "bp-fill-tint bp-stroke-thin" }
                    polygon { points: "198,144 130,174 130,184 198,154", class: "bp-fill-surface bp-stroke-thin" }
                    // Standing display panel in axonometric offset
                    polygon { points: "84,66 168,48 168,120 84,138", class: "bp-fill-surface bp-stroke" }
                    polygon { points: "92,74 160,60 160,110 92,124", class: "bp-fill-tint bp-stroke-thin" }
                    // Play glyph inside screen
                    polygon { points: "118,86 118,104 138,91", class: "bp-stroke-accent" }
                    // Dashed projection guides
                    line { x1: "84", y1: "138", x2: "62", y2: "144", class: "bp-dash" }
                    line { x1: "168", y1: "120", x2: "198", y2: "144", class: "bp-dash" }
                    // Index tag 01
                    rect { x: "52", y: "48", width: "26", height: "18", rx: "3", class: "bp-tag-box" }
                    text { x: "65", y: "60", class: "bp-tag-text", "text-anchor": "middle", "01" }
                    text { x: "130", y: "208", class: "bp-title", "text-anchor": "middle", "Media Theatre" }
                    text { x: "130", y: "223", class: "bp-label", "text-anchor": "middle", "0ms STREAM · LOCAL" }
                }

                // STATION 02: Isometric Convert Chamber & Document Stack
                g { class: "bp-node",
                    // Base platform
                    polygon { points: "380,184 466,144 380,104 294,144", class: "bp-fill-surface bp-stroke" }
                    polygon { points: "294,144 380,184 380,194 294,154", class: "bp-fill-tint bp-stroke-thin" }
                    polygon { points: "466,144 380,184 380,194 466,154", class: "bp-fill-surface bp-stroke-thin" }
                    // Stacked isometric layers inside chamber
                    polygon { points: "380,152 436,126 380,100 324,126", class: "bp-fill-tint bp-stroke-thin" }
                    polygon { points: "380,136 436,110 380,84 324,110", class: "bp-fill-surface bp-stroke-thin" }
                    polygon { points: "380,120 436,94 380,68 324,94", class: "bp-fill-surface bp-stroke" }
                    // Calibration ring / crosshair on top sheet
                    ellipse { cx: "380", cy: "94", rx: "20", ry: "10", class: "bp-stroke-accent" }
                    line { x1: "366", y1: "94", x2: "394", y2: "94", class: "bp-dash" }
                    line { x1: "380", y1: "86", x2: "380", y2: "102", class: "bp-dash" }
                    // Vertical wireframe chamber edges
                    line { x1: "324", y1: "64", x2: "324", y2: "126", class: "bp-dash" }
                    line { x1: "436", y1: "64", x2: "436", y2: "126", class: "bp-dash" }
                    // Index tag 02
                    rect { x: "292", y: "48", width: "26", height: "18", rx: "3", class: "bp-tag-box" }
                    text { x: "305", y: "60", class: "bp-tag-text", "text-anchor": "middle", "02" }
                    text { x: "380", y: "212", class: "bp-title", "text-anchor": "middle", "Convert & PDF Studio" }
                    text { x: "380", y: "227", class: "bp-label", "text-anchor": "middle", "FFMPEG · FITZ · OCR" }
                }

                // STATION 03: Isometric Vault & Storage Towers
                g { class: "bp-node",
                    // Server / vault tower A
                    polygon { points: "590,74 624,58 658,74 624,90", class: "bp-fill-surface bp-stroke" }
                    polygon { points: "590,74 624,90 624,162 590,146", class: "bp-fill-tint bp-stroke" }
                    polygon { points: "624,90 658,74 658,146 624,162", class: "bp-fill-surface bp-stroke" }
                    line { x1: "598", y1: "92", x2: "616", y2: "100", class: "bp-stroke-thin" }
                    line { x1: "598", y1: "104", x2: "616", y2: "112", class: "bp-stroke-thin" }
                    line { x1: "598", y1: "116", x2: "616", y2: "124", class: "bp-stroke-thin" }
                    // Tower B offset
                    polygon { points: "648,96 680,82 710,96 680,110", class: "bp-fill-surface bp-stroke" }
                    polygon { points: "648,96 680,110 680,176 648,162", class: "bp-fill-tint bp-stroke" }
                    polygon { points: "680,110 710,96 710,162 680,176", class: "bp-fill-surface bp-stroke" }
                    line { x1: "656", y1: "114", x2: "672", y2: "122", class: "bp-stroke-thin" }
                    line { x1: "656", y1: "126", x2: "672", y2: "134", class: "bp-stroke-thin" }
                    // Knowledge graph mini-triad
                    circle { cx: "566", cy: "118", r: "4", class: "bp-stroke-accent" }
                    circle { cx: "580", cy: "148", r: "4", class: "bp-stroke-accent" }
                    line { x1: "568", y1: "122", x2: "578", y2: "144", class: "bp-stroke-thin" }
                    line { x1: "570", y1: "118", x2: "590", y2: "118", class: "bp-dash" }
                    // Index tag 03
                    rect { x: "554", y: "48", width: "26", height: "18", rx: "3", class: "bp-tag-box" }
                    text { x: "567", y: "60", class: "bp-tag-text", "text-anchor": "middle", "03" }
                    text { x: "638", y: "208", class: "bp-title", "text-anchor": "middle", "Vault & Cloud Sync" }
                    text { x: "638", y: "223", class: "bp-label", "text-anchor": "middle", "MARKDOWN · WEBDAV · SMB" }
                }
            }
        },
        BlueprintKind::DropStack => rsx! {
            svg {
                class: "{full_class}",
                view_box: "0 0 180 108",
                fill: "none",
                "aria-hidden": "true",
                // Corner calibration hairlines
                path { d: "M 14 10 H 24 M 14 10 V 20 M 166 10 H 156 M 166 10 V 20 M 14 98 H 24 M 14 98 V 88 M 166 98 H 156 M 166 98 V 88", class: "bp-tick" }
                // Bottom isometric sheet layers
                polygon { points: "90,94 142,72 90,50 38,72", class: "bp-fill-tint bp-stroke-thin" }
                polygon { points: "90,82 142,60 90,38 38,60", class: "bp-fill-surface bp-stroke" }
                // Floating top sheet dropping in along axis
                line { x1: "90", y1: "10", x2: "90", y2: "46", class: "bp-dash" }
                polygon { points: "90,56 134,37 90,18 46,37", class: "bp-fill-surface bp-stroke-accent bp-flow-line" }
                line { x1: "72", y1: "36", x2: "108", y2: "36", class: "bp-stroke-thin" }
                line { x1: "80", y1: "42", x2: "100", y2: "42", class: "bp-stroke-thin" }
                // Axis & dimension callout
                path { d: "M 86 15 L 90 10 L 94 15", class: "bp-stroke-accent" }
                text { x: "148", y: "24", class: "bp-label", "text-anchor": "middle", "01 DROP" }
            }
        },
        BlueprintKind::MediaStream => rsx! {
            svg {
                class: "{full_class}",
                view_box: "0 0 210 112",
                fill: "none",
                "aria-hidden": "true",
                path { d: "M 12 10 H 22 M 12 10 V 20 M 198 10 H 188 M 198 10 V 20 M 12 102 H 22 M 12 102 V 92 M 198 102 H 188 M 198 102 V 92", class: "bp-tick" }
                // Local disk prism (left)
                polygon { points: "44,44 68,34 92,44 68,54", class: "bp-fill-surface bp-stroke" }
                polygon { points: "44,44 68,54 68,84 44,74", class: "bp-fill-tint bp-stroke" }
                polygon { points: "68,54 92,44 92,74 68,84", class: "bp-fill-surface bp-stroke" }
                // Direct zero-copy connector
                path { d: "M 92 58 H 124", class: "bp-flow-line" }
                path { d: "M 118 54 L 125 58 L 118 62", class: "bp-stroke-accent" }
                // Isometric 1.43:1 cinema viewport (right)
                polygon { points: "126,26 190,14 190,78 126,90", class: "bp-fill-surface bp-stroke" }
                polygon { points: "132,34 184,24 184,68 132,78", class: "bp-fill-tint bp-stroke-thin" }
                polygon { points: "152,44 152,60 168,49", class: "bp-stroke-accent" }
                text { x: "105", y: "101", class: "bp-label", "text-anchor": "middle", "0ms DIRECT STREAM · 1.43:1" }
            }
        },
        BlueprintKind::StorageTree => rsx! {
            svg {
                class: "{full_class}",
                view_box: "0 0 560 88",
                fill: "none",
                "aria-hidden": "true",
                rect { x: "2", y: "4", width: "556", height: "80", rx: "6", class: "bp-frame bp-fill-surface" }
                // Connector bus
                path { d: "M 134 44 H 214 M 214 20 V 68 M 214 20 H 254 M 214 44 H 254 M 214 68 H 254", class: "bp-flow-line" }
                // Root node (left)
                polygon { points: "30,34 48,26 66,34 48,42", class: "bp-fill-tint bp-stroke" }
                polygon { points: "30,34 48,42 48,58 30,50", class: "bp-fill-surface bp-stroke-thin" }
                polygon { points: "48,42 66,34 66,50 48,58", class: "bp-fill-tint bp-stroke-thin" }
                text { x: "76", y: "41", class: "bp-title", "Workspace Root" }
                text { x: "76", y: "54", class: "bp-label", "SANDBOXED DIR" }

                // Branch nodes (right)
                g { class: "bp-node",
                    rect { x: "256", y: "10", width: "284", height: "20", rx: "4", class: "bp-fill-tint bp-stroke-thin" }
                    text { x: "266", y: "23", class: "bp-tag-text", "01" }
                    text { x: "290", y: "23", class: "bp-label", "/uploads  ·  Incoming media & staging queue" }
                }
                g { class: "bp-node",
                    rect { x: "256", y: "34", width: "284", height: "20", rx: "4", class: "bp-fill-tint bp-stroke-thin" }
                    text { x: "266", y: "47", class: "bp-tag-text", "02" }
                    text { x: "290", y: "47", class: "bp-label", "/converted  ·  Rendered outputs & PDF exports" }
                }
                g { class: "bp-node",
                    rect { x: "256", y: "58", width: "284", height: "20", rx: "4", class: "bp-fill-tint bp-stroke-thin" }
                    text { x: "266", y: "71", class: "bp-tag-text", "03" }
                    text { x: "290", y: "71", class: "bp-label", "/vault  ·  Local Markdown notes & graph links" }
                }
            }
        },
    }
}
