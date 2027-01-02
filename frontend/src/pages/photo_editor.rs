//! 100% offline full-screen Photo Editor modal powered by HTML5 `<canvas>`.
//! Supports 7 offline tool tabs: Crop, Adjust, Style (Filters), Text, Markup, Pixelate/Blur, and Frame/Watermark.

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum EditorTab {
    Crop,
    Adjust,
    Style,
    Text,
    Markup,
    Pixelate,
    Frame,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct EditorState {
    // Crop & transform
    crop_ratio: String, // "free" | "1:1" | "4:3" | "16:9" | "9:16"
    rotate_deg: i32,    // 0, 90, 180, 270
    flip_h: bool,
    flip_v: bool,
    straighten: f64, // -45.0..=45.0
    tilt_h: f64,     // -25.0..=25.0
    tilt_v: f64,     // -25.0..=25.0
    // Adjust
    exposure: i32,   // -100..=100
    brilliance: i32, // -100..=100
    highlights: i32, // -100..=100
    shadows: i32,    // -100..=100
    contrast: i32,   // -100..=100
    brightness: i32, // -100..=100
    saturation: i32, // -100..=100
    warmth: i32,     // -100..=100
    sharpness: i32,  // 0..=100
    // Style filter
    filter: String, // "original" | "fresh" | "vintage" | "film" | "bw" | "vivid"
    // Text stamp
    text_value: String,
    text_color: String,
    text_size: u32,
    text_x: f64, // 10.0..=90.0 (%)
    text_y: f64, // 10.0..=90.0 (%)
    text_font: String, // "system" | "serif" | "mono" | "impact"
    text_bg: bool,
    text_shadow: bool,
    // Frame / watermark
    frame_size: u32, // 0..=48
    frame_color: String,
    watermark_text: String,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            crop_ratio: "free".to_string(),
            rotate_deg: 0,
            flip_h: false,
            flip_v: false,
            straighten: 0.0,
            tilt_h: 0.0,
            tilt_v: 0.0,
            exposure: 0,
            brilliance: 0,
            highlights: 0,
            shadows: 0,
            contrast: 0,
            brightness: 0,
            saturation: 0,
            warmth: 0,
            sharpness: 0,
            filter: "original".to_string(),
            text_value: String::new(),
            text_color: "#ffffff".to_string(),
            text_size: 42,
            text_x: 50.0,
            text_y: 22.0,
            text_font: "system".to_string(),
            text_bg: false,
            text_shadow: true,
            frame_size: 0,
            frame_color: "#ffffff".to_string(),
            watermark_text: String::new(),
        }
    }
}

fn build_edited_name(original: &str, ext: &str) -> String {
    let stem = original
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(original);
    format!("{stem}_edited.{ext}")
}

fn push_editor_history(
    mut state: Signal<EditorState>,
    mut undo_stack: Signal<Vec<EditorState>>,
    mut redo_stack: Signal<Vec<EditorState>>,
    next: EditorState,
) {
    let prev = state.peek().clone();
    undo_stack.write().push(prev);
    redo_stack.write().clear();
    state.set(next);
}

#[component]
pub(super) fn PhotoEditorModal(
    image_url: String,
    filename: String,
    on_close: EventHandler<()>,
) -> Element {
    let mut toast = use_toast();

    let mut active_tab = use_signal(|| EditorTab::Crop);
    let mut state = use_signal(EditorState::default);
    let mut undo_stack = use_signal(Vec::<EditorState>::new);
    let mut redo_stack = use_signal(Vec::<EditorState>::new);
    let mut compare_original = use_signal(|| false);

    // Export / quality menu
    let mut quality_open = use_signal(|| false);
    let mut export_mime = use_signal(|| "image/jpeg".to_string());
    let mut export_quality = use_signal(|| 0.92f64);
    let mut export_label = use_signal(|| "JPG 92%".to_string());

    // Markup & Pixelate tool settings
    let mut markup_tool = use_signal(|| "pen".to_string()); // "pen" | "highlighter" | "eraser"
    let mut markup_color = use_signal(|| "#38bdf8".to_string());
    let mut markup_size = use_signal(|| 6u32);
    let mut pixel_style = use_signal(|| "square".to_string()); // "square" | "round" | "blur"
    let mut pixel_size = use_signal(|| 22u32);

    // Mount canvas engine once
    let init_url = image_url.clone();
    use_effect(move || {
        let url_json = serde_json::to_string(&init_url).unwrap_or_else(|_| "\"\"".to_string());
        let script = format!(
            r##"
            (function() {{
                const srcUrl = {url_json};
                const base = document.getElementById("pe-base-canvas");
                const ink = document.getElementById("pe-ink-canvas");
                if (!base || !ink) return;
                const img = new Image();
                img.crossOrigin = "anonymous";
                const state = {{
                    img: null,
                    drawing: false,
                    mode: "none",
                    tool: "pen",
                    color: "#38bdf8",
                    size: 6,
                    pixelStyle: "square",
                    pixelSize: 22,
                    lastX: 0,
                    lastY: 0,
                    cfg: null,
                    compare: false,
                }};
                window.__peEngine = state;

                function cssFilter(c) {{
                    const b = 1 + (c.brightness + c.exposure * 0.8 + c.brilliance * 0.35 + c.shadows * 0.25 + c.highlights * 0.15) / 100;
                    const ct = 1 + (c.contrast + c.sharpness * 0.2 + c.brilliance * 0.2) / 100;
                    const s = 1 + (c.saturation + c.brilliance * 0.15) / 100;
                    let extra = "";
                    if (c.warmth > 0) extra += ` sepia(${{(c.warmth * 0.45).toFixed(1)}}%)`;
                    else if (c.warmth < 0) extra += ` hue-rotate(${{(c.warmth * 0.25).toFixed(1)}}deg)`;
                    if (c.filter === "fresh") extra += " brightness(1.06) saturate(1.18) contrast(1.04)";
                    else if (c.filter === "vintage") extra += " sepia(0.38) contrast(0.94) brightness(1.03)";
                    else if (c.filter === "film") extra += " contrast(1.12) saturate(0.86) sepia(0.14)";
                    else if (c.filter === "bw") extra += " grayscale(1) contrast(1.12)";
                    else if (c.filter === "vivid") extra += " saturate(1.42) contrast(1.12)";
                    return `brightness(${{Math.max(0.1, b).toFixed(2)}}) contrast(${{Math.max(0.1, ct).toFixed(2)}}) saturate(${{Math.max(0, s).toFixed(2)}})${{extra}}`;
                }}

                function computeCrop(iw, ih, ratio) {{
                    let tw = iw, th = ih;
                    if (ratio === "1:1") {{ tw = th = Math.min(iw, ih); }}
                    else if (ratio === "4:3") {{ if (iw / ih > 4 / 3) tw = ih * 4 / 3; else th = iw * 3 / 4; }}
                    else if (ratio === "16:9") {{ if (iw / ih > 16 / 9) tw = ih * 16 / 9; else th = iw * 9 / 16; }}
                    else if (ratio === "9:16") {{ if (iw / ih > 9 / 16) tw = ih * 9 / 16; else th = iw * 16 / 9; }}
                    return {{ sx: (iw - tw) / 2, sy: (ih - th) / 2, sw: tw, sh: th }};
                }}

                state.render = function(cfg, compareOriginal) {{
                    if (cfg) state.cfg = cfg;
                    if (typeof compareOriginal === "boolean") state.compare = compareOriginal;
                    if (!state.img || !state.cfg) return;
                    const c = state.cfg;
                    const iw = state.img.naturalWidth || state.img.width;
                    const ih = state.img.naturalHeight || state.img.height;
                    const maxDim = 1600;
                    const scale = Math.min(1, maxDim / Math.max(iw, ih));
                    const cr = state.compare ? {{ sx: 0, sy: 0, sw: iw, sh: ih }} : computeCrop(iw, ih, c.crop_ratio);
                    const rot = state.compare ? 0 : ((c.rotate_deg % 360) + 360) % 360;
                    const swapped = rot === 90 || rot === 270;
                    const outW = Math.max(1, Math.round((swapped ? cr.sh : cr.sw) * scale));
                    const outH = Math.max(1, Math.round((swapped ? cr.sw : cr.sh) * scale));
                    const pad = state.compare ? 0 : (c.frame_size || 0);
                    const fw = outW + pad * 2;
                    const fh = outH + pad * 2;
                    if (base.width !== fw || base.height !== fh) {{
                        base.width = fw; base.height = fh;
                        ink.width = fw; ink.height = fh;
                    }}
                    const ctx = base.getContext("2d");
                    ctx.save();
                    ctx.clearRect(0, 0, fw, fh);
                    if (pad > 0) {{
                        ctx.fillStyle = c.frame_color || "#ffffff";
                        ctx.fillRect(0, 0, fw, fh);
                    }}
                    ctx.translate(fw / 2, fh / 2);
                    if (!state.compare) {{
                        ctx.rotate(((rot + (c.straighten || 0)) * Math.PI) / 180);
                        const tiltH = ((c.tilt_h || 0) * Math.PI) / 180;
                        const tiltV = ((c.tilt_v || 0) * Math.PI) / 180;
                        if (tiltH !== 0 || tiltV !== 0) {{
                            ctx.transform(1, Math.tan(tiltV), Math.tan(tiltH), 1, 0, 0);
                        }}
                        ctx.scale(c.flip_h ? -1 : 1, c.flip_v ? -1 : 1);
                        ctx.filter = cssFilter(c);
                    }}
                    const dw = (swapped ? outH : outW);
                    const dh = (swapped ? outW : outH);
                    ctx.drawImage(state.img, cr.sx, cr.sy, cr.sw, cr.sh, -dw / 2, -dh / 2, dw, dh);
                    ctx.restore();

                    if (!state.compare && c.text_value && c.text_value.trim()) {{
                        ctx.save();
                        const sz = Math.max(14, (c.text_size || 42) * scale);
                        const fontMap = {{
                            serif: "Georgia, serif",
                            mono: "ui-monospace, monospace",
                            impact: "Impact, sans-serif",
                        }};
                        const fam = fontMap[c.text_font] || "system-ui, sans-serif";
                        ctx.font = `700 ${{sz}}px ${{fam}}`;
                        ctx.textAlign = "center";
                        ctx.textBaseline = "middle";
                        const txt = c.text_value.trim();
                        const xp = typeof c.text_x === "number" ? c.text_x : 50;
                        const yp = typeof c.text_y === "number" ? c.text_y : 22;
                        const tx = fw * (Math.max(5, Math.min(95, xp)) / 100);
                        const ty = fh * (Math.max(5, Math.min(95, yp)) / 100);
                        if (c.text_bg) {{
                            const m = ctx.measureText(txt);
                            ctx.fillStyle = "rgba(0,0,0,0.62)";
                            ctx.fillRect(tx - m.width / 2 - 14, ty - sz * 0.72, m.width + 28, sz * 1.44);
                        }}
                        if (c.text_shadow) {{
                            ctx.shadowColor = "rgba(0,0,0,0.75)";
                            ctx.shadowBlur = 10;
                        }}
                        ctx.fillStyle = c.text_color || "#ffffff";
                        ctx.fillText(txt, tx, ty);
                        ctx.restore();
                    }}

                    if (!state.compare && c.watermark_text && c.watermark_text.trim()) {{
                        ctx.save();
                        const wsz = Math.max(12, Math.round(fw * 0.026));
                        ctx.font = `600 ${{wsz}}px system-ui, sans-serif`;
                        ctx.textAlign = "right";
                        ctx.fillStyle = "rgba(255,255,255,0.78)";
                        ctx.shadowColor = "rgba(0,0,0,0.6)";
                        ctx.shadowBlur = 6;
                        ctx.fillText(c.watermark_text.trim(), fw - pad - 18, fh - pad - 18);
                        ctx.restore();
                    }}
                    ink.style.opacity = state.compare ? "0" : "1";
                }};

                state.clearInk = function() {{
                    const ictx = ink.getContext("2d");
                    ictx.clearRect(0, 0, ink.width, ink.height);
                }};

                state.exportDataUrl = function(mime, q) {{
                    const out = document.createElement("canvas");
                    out.width = base.width;
                    out.height = base.height;
                    const octx = out.getContext("2d");
                    octx.drawImage(base, 0, 0);
                    octx.drawImage(ink, 0, 0);
                    return out.toDataURL(mime || "image/jpeg", q || 0.92);
                }};

                function canvasPos(e) {{
                    const r = ink.getBoundingClientRect();
                    return {{
                        x: ((e.clientX - r.left) / Math.max(1, r.width)) * ink.width,
                        y: ((e.clientY - r.top) / Math.max(1, r.height)) * ink.height,
                    }};
                }}

                function applyPixelBrush(x, y) {{
                    const ictx = ink.getContext("2d");
                    const bctx = base.getContext("2d");
                    const sz = Math.max(8, state.pixelSize);
                    const rx = Math.max(0, Math.min(base.width - 1, Math.floor(x - sz / 2)));
                    const ry = Math.max(0, Math.min(base.height - 1, Math.floor(y - sz / 2)));
                    const rw = Math.min(sz, base.width - rx);
                    const rh = Math.min(sz, base.height - ry);
                    if (rw <= 0 || rh <= 0) return;
                    const p = bctx.getImageData(rx + Math.floor(rw / 2), ry + Math.floor(rh / 2), 1, 1).data;
                    ictx.save();
                    if (state.pixelStyle === "blur") {{
                        ictx.fillStyle = `rgba(${{p[0]}},${{p[1]}},${{p[2]}},0.55)`;
                        ictx.beginPath();
                        ictx.arc(x, y, sz * 0.65, 0, Math.PI * 2);
                        ictx.fill();
                    }} else if (state.pixelStyle === "round") {{
                        ictx.fillStyle = `rgb(${{p[0]}},${{p[1]}},${{p[2]}})`;
                        ictx.beginPath();
                        ictx.arc(x, y, sz * 0.5, 0, Math.PI * 2);
                        ictx.fill();
                    }} else {{
                        const bx = Math.floor(x / sz) * sz;
                        const by = Math.floor(y / sz) * sz;
                        ictx.fillStyle = `rgb(${{p[0]}},${{p[1]}},${{p[2]}})`;
                        ictx.fillRect(bx, by, sz, sz);
                    }}
                    ictx.restore();
                }}

                ink.addEventListener("pointerdown", function(e) {{
                    if (state.mode === "none" || state.compare) return;
                    state.drawing = true;
                    const pt = canvasPos(e);
                    state.lastX = pt.x; state.lastY = pt.y;
                    if (state.mode === "pixelate") applyPixelBrush(pt.x, pt.y);
                }});
                ink.addEventListener("pointermove", function(e) {{
                    if (!state.drawing) return;
                    const pt = canvasPos(e);
                    if (state.mode === "pixelate") {{
                        applyPixelBrush(pt.x, pt.y);
                    }} else if (state.mode === "markup") {{
                        const ictx = ink.getContext("2d");
                        ictx.save();
                        ictx.lineCap = "round";
                        ictx.lineJoin = "round";
                        if (state.tool === "eraser") {{
                            ictx.globalCompositeOperation = "destination-out";
                            ictx.lineWidth = state.size * 2.5;
                        }} else if (state.tool === "highlighter") {{
                            ictx.globalAlpha = 0.35;
                            ictx.strokeStyle = state.color;
                            ictx.lineWidth = state.size * 2.2;
                        }} else {{
                            ictx.strokeStyle = state.color;
                            ictx.lineWidth = state.size;
                        }}
                        ictx.beginPath();
                        ictx.moveTo(state.lastX, state.lastY);
                        ictx.lineTo(pt.x, pt.y);
                        ictx.stroke();
                        ictx.restore();
                    }}
                    state.lastX = pt.x; state.lastY = pt.y;
                }});
                window.addEventListener("pointerup", function() {{ state.drawing = false; }});

                img.onload = function() {{
                    state.img = img;
                    state.render(state.cfg, state.compare);
                }};
                img.src = srcUrl;
            }})();
            "##
        );
        let _ = document::eval(&script);
    });

    // Re-render whenever state or compare toggle changes
    let cur_state = state();
    let cur_compare = compare_original();
    let cur_tab = active_tab();
    let cur_tool = markup_tool();
    let cur_color = markup_color();
    let cur_msize = markup_size();
    let cur_pstyle = pixel_style();
    let cur_psize = pixel_size();
    use_effect(use_reactive(
        &(cur_state, cur_compare, cur_tab, cur_tool, cur_color, cur_msize, cur_pstyle, cur_psize),
        move |(st, cmp, tab, tool, color, msize, pstyle, psize)| {
            let mode = match tab {
                EditorTab::Markup => "markup",
                EditorTab::Pixelate => "pixelate",
                _ => "none",
            };
            let cfg_json = serde_json::to_string(&st).unwrap_or_else(|_| "{}".to_string());
            let tool_json = serde_json::to_string(&tool).unwrap_or_else(|_| "\"pen\"".to_string());
            let color_json = serde_json::to_string(&color).unwrap_or_else(|_| "\"#38bdf8\"".to_string());
            let pstyle_json = serde_json::to_string(&pstyle).unwrap_or_else(|_| "\"square\"".to_string());
            let _ = document::eval(&format!(
                r##"
                if (window.__peEngine) {{
                    window.__peEngine.mode = "{mode}";
                    window.__peEngine.tool = {tool_json};
                    window.__peEngine.color = {color_json};
                    window.__peEngine.size = {msize};
                    window.__peEngine.pixelStyle = {pstyle_json};
                    window.__peEngine.pixelSize = {psize};
                    window.__peEngine.render({cfg_json}, {cmp});
                }}
                "##
            ));
        },
    ));

    let save_name = filename.clone();
    let can_undo = !undo_stack.read().is_empty();
    let can_redo = !redo_stack.read().is_empty();

    rsx! {
        div { class: "pe-overlay", role: "dialog", aria_label: "Photo Editor",
            // Top Bar: Cancel | Quality ▾ | Save
            div { class: "pe-topbar",
                button {
                    class: "pe-top-pill",
                    r#type: "button",
                    onclick: move |_| on_close.call(()),
                    "Cancel"
                }
                div { class: "pe-quality-wrap",
                    button {
                        class: "pe-top-pill",
                        r#type: "button",
                        onclick: move |_| quality_open.set(!quality_open()),
                        "{export_label()} ▾"
                    }
                    if quality_open() {
                        div { class: "pe-quality-menu",
                            for (lbl, mime, q) in [
                                ("JPG 92%", "image/jpeg", 0.92f64),
                                ("JPG 80%", "image/jpeg", 0.80f64),
                                ("WebP 85%", "image/webp", 0.85f64),
                                ("PNG Lossless", "image/png", 1.0f64),
                            ] {
                                button {
                                    class: "pe-quality-item",
                                    r#type: "button",
                                    onclick: move |_| {
                                        export_label.set(lbl.to_string());
                                        export_mime.set(mime.to_string());
                                        export_quality.set(q);
                                        quality_open.set(false);
                                    },
                                    "{lbl}"
                                }
                            }
                        }
                    }
                }
                button {
                    class: "pe-top-pill is-primary",
                    r#type: "button",
                    onclick: move |_| {
                        let mime = export_mime();
                        let q = export_quality();
                        let ext = match mime.as_str() {
                            "image/png" => "png",
                            "image/webp" => "webp",
                            _ => "jpg",
                        };
                        let out_name = build_edited_name(&save_name, ext);
                        let mime_json = serde_json::to_string(&mime).unwrap_or_else(|_| "\"image/jpeg\"".to_string());
                        let name_json = serde_json::to_string(&out_name).unwrap_or_else(|_| "\"edited.jpg\"".to_string());
                        let _ = document::eval(&format!(
                            r##"
                            if (window.__peEngine) {{
                                const url = window.__peEngine.exportDataUrl({mime_json}, {q});
                                const a = document.createElement("a");
                                a.href = url;
                                a.download = {name_json};
                                document.body.appendChild(a);
                                a.click();
                                a.remove();
                            }}
                            "##
                        ));
                        toast.success(format!("Saved {out_name}"));
                    },
                    "Save"
                }
            }

            // Canvas Stage
            div { class: "pe-stage",
                div { class: "pe-canvas-stack",
                    canvas { id: "pe-base-canvas", class: "pe-canvas" }
                    canvas { id: "pe-ink-canvas", class: "pe-canvas pe-ink-layer" }
                }
            }

            // Utility Row: Undo | Redo | Compare Before/After
            div { class: "pe-util-row",
                button {
                    class: "pe-util-btn",
                    r#type: "button",
                    disabled: !can_undo,
                    onclick: move |_| {
                        if let Some(prev) = undo_stack.write().pop() {
                            redo_stack.write().push(state.peek().clone());
                            state.set(prev);
                        }
                    },
                    Icon { kind: IconKind::Undo, size: 17 }
                }
                button {
                    class: "pe-util-btn",
                    r#type: "button",
                    disabled: !can_redo,
                    onclick: move |_| {
                        if let Some(next) = redo_stack.write().pop() {
                            undo_stack.write().push(state.peek().clone());
                            state.set(next);
                        }
                    },
                    Icon { kind: IconKind::Redo, size: 17 }
                }
                button {
                    class: if compare_original() { "pe-util-btn active" } else { "pe-util-btn" },
                    r#type: "button",
                    title: "Compare original",
                    onclick: move |_| compare_original.set(!compare_original()),
                    "Before / After"
                }
            }

            // Active Tab Controls
            div { class: "pe-panel",
                match active_tab() {
                    EditorTab::Crop => rsx! {
                        div { class: "pe-row",
                            for (val, label) in [("free", "Free"), ("1:1", "1:1"), ("4:3", "4:3"), ("16:9", "16:9"), ("9:16", "9:16")] {
                                button {
                                    class: if state().crop_ratio == val { "pe-chip active" } else { "pe-chip" },
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut n = state.peek().clone();
                                        n.crop_ratio = val.to_string();
                                        push_editor_history(state, undo_stack, redo_stack, n);
                                    },
                                    "{label}"
                                }
                            }
                            button {
                                class: "pe-chip",
                                r#type: "button",
                                onclick: move |_| {
                                    let mut n = state.peek().clone();
                                    n.rotate_deg = (n.rotate_deg + 90) % 360;
                                    push_editor_history(state, undo_stack, redo_stack, n);
                                },
                                "Rotate 90°"
                            }
                            button {
                                class: if state().flip_h { "pe-chip active" } else { "pe-chip" },
                                r#type: "button",
                                onclick: move |_| {
                                    let mut n = state.peek().clone();
                                    n.flip_h = !n.flip_h;
                                    push_editor_history(state, undo_stack, redo_stack, n);
                                },
                                "Flip H"
                            }
                            button {
                                class: if state().flip_v { "pe-chip active" } else { "pe-chip" },
                                r#type: "button",
                                onclick: move |_| {
                                    let mut n = state.peek().clone();
                                    n.flip_v = !n.flip_v;
                                    push_editor_history(state, undo_stack, redo_stack, n);
                                },
                                "Flip V"
                            }
                        }
                        div { class: "pe-sliders-grid",
                            div { class: "pe-slider-row",
                                span { "Straighten {state().straighten:.0}°" }
                                input {
                                    r#type: "range",
                                    min: "-45",
                                    max: "45",
                                    step: "1",
                                    value: "{state().straighten}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<f64>() {
                                            state.write().straighten = v;
                                        }
                                    },
                                }
                            }
                            div { class: "pe-slider-row",
                                span { "Tilt H {state().tilt_h:.0}°" }
                                input {
                                    r#type: "range",
                                    min: "-25",
                                    max: "25",
                                    step: "1",
                                    value: "{state().tilt_h}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<f64>() {
                                            state.write().tilt_h = v;
                                        }
                                    },
                                }
                            }
                            div { class: "pe-slider-row",
                                span { "Tilt V {state().tilt_v:.0}°" }
                                input {
                                    r#type: "range",
                                    min: "-25",
                                    max: "25",
                                    step: "1",
                                    value: "{state().tilt_v}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<f64>() {
                                            state.write().tilt_v = v;
                                        }
                                    },
                                }
                            }
                        }
                    },
                    EditorTab::Adjust => rsx! {
                        div { class: "pe-row",
                            button {
                                class: "pe-chip active",
                                r#type: "button",
                                onclick: move |_| {
                                    let mut n = state.peek().clone();
                                    n.exposure = 8;
                                    n.brilliance = 18;
                                    n.contrast = 12;
                                    n.saturation = 10;
                                    push_editor_history(state, undo_stack, redo_stack, n);
                                },
                                "Auto"
                            }
                            button {
                                class: "pe-chip",
                                r#type: "button",
                                onclick: move |_| push_editor_history(state, undo_stack, redo_stack, EditorState::default()),
                                "Reset"
                            }
                        }
                        div { class: "pe-sliders-grid",
                            div { class: "pe-slider-row",
                                span { "Exposure {state().exposure}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().exposure}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().exposure = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Brilliance {state().brilliance}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().brilliance}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().brilliance = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Highlights {state().highlights}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().highlights}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().highlights = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Shadows {state().shadows}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().shadows}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().shadows = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Contrast {state().contrast}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().contrast}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().contrast = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Brightness {state().brightness}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().brightness}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().brightness = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Saturation {state().saturation}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().saturation}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().saturation = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Warmth {state().warmth}" }
                                input { r#type: "range", min: "-100", max: "100", value: "{state().warmth}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().warmth = v; } } }
                            }
                            div { class: "pe-slider-row",
                                span { "Sharpness {state().sharpness}" }
                                input { r#type: "range", min: "0", max: "100", value: "{state().sharpness}", oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().sharpness = v; } } }
                            }
                        }
                    },
                    EditorTab::Style => rsx! {
                        div { class: "pe-filter-strip",
                            for (val, label, preview_filter) in [
                                ("original", "Original", "none"),
                                ("fresh", "Fresh", "brightness(1.06) saturate(1.18) contrast(1.04)"),
                                ("vintage", "Vintage", "sepia(0.38) contrast(0.94) brightness(1.03)"),
                                ("film", "Film", "contrast(1.12) saturate(0.86) sepia(0.14)"),
                                ("bw", "B&W", "grayscale(1) contrast(1.12)"),
                                ("vivid", "Vivid", "saturate(1.42) contrast(1.12)"),
                            ] {
                                button {
                                    class: if state().filter == val { "pe-filter-card active" } else { "pe-filter-card" },
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut n = state.peek().clone();
                                        n.filter = val.to_string();
                                        push_editor_history(state, undo_stack, redo_stack, n);
                                    },
                                    img {
                                        class: "pe-filter-thumb",
                                        src: "{image_url}",
                                        alt: "{label}",
                                        style: "filter: {preview_filter};",
                                    }
                                    span { class: "pe-filter-label", "{label}" }
                                }
                            }
                        }
                    },
                    EditorTab::Text => rsx! {
                        div { class: "pe-row",
                            input {
                                class: "pe-input",
                                r#type: "text",
                                placeholder: "Overlay text stamp…",
                                value: "{state().text_value}",
                                oninput: move |e| state.write().text_value = e.value(),
                            }
                        }
                        div { class: "pe-row",
                            for (font_val, font_label) in [
                                ("system", "System"),
                                ("serif", "Serif"),
                                ("mono", "Mono"),
                                ("impact", "Impact"),
                            ] {
                                button {
                                    class: if state().text_font == font_val { "pe-chip active" } else { "pe-chip" },
                                    r#type: "button",
                                    onclick: move |_| state.write().text_font = font_val.to_string(),
                                    "{font_label}"
                                }
                            }
                            for col in ["#ffffff", "#000000", "#38bdf8", "#facc15", "#f87171"] {
                                button {
                                    class: if state().text_color == col { "pe-swatch active" } else { "pe-swatch" },
                                    style: "background: {col};",
                                    r#type: "button",
                                    onclick: move |_| state.write().text_color = col.to_string(),
                                }
                            }
                            button {
                                class: if state().text_bg { "pe-chip active" } else { "pe-chip" },
                                r#type: "button",
                                onclick: move |_| { let mut w = state.write(); w.text_bg = !w.text_bg; },
                                "BG"
                            }
                            button {
                                class: if state().text_shadow { "pe-chip active" } else { "pe-chip" },
                                r#type: "button",
                                onclick: move |_| { let mut w = state.write(); w.text_shadow = !w.text_shadow; },
                                "Shadow"
                            }
                        }
                        div { class: "pe-sliders-grid",
                            div { class: "pe-slider-row",
                                span { "Size {state().text_size}px" }
                                input {
                                    r#type: "range",
                                    min: "18",
                                    max: "96",
                                    value: "{state().text_size}",
                                    oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().text_size = v; } },
                                }
                            }
                            div { class: "pe-slider-row",
                                span { "X {state().text_x:.0}%" }
                                input {
                                    r#type: "range",
                                    min: "10",
                                    max: "90",
                                    value: "{state().text_x}",
                                    oninput: move |e| { if let Ok(v) = e.value().parse::<f64>() { state.write().text_x = v; } },
                                }
                            }
                            div { class: "pe-slider-row",
                                span { "Y {state().text_y:.0}%" }
                                input {
                                    r#type: "range",
                                    min: "10",
                                    max: "90",
                                    value: "{state().text_y}",
                                    oninput: move |e| { if let Ok(v) = e.value().parse::<f64>() { state.write().text_y = v; } },
                                }
                            }
                        }
                    },
                    EditorTab::Markup => rsx! {
                        div { class: "pe-row",
                            for (val, label) in [("pen", "Pen"), ("highlighter", "Highlighter"), ("eraser", "Eraser")] {
                                button {
                                    class: if markup_tool() == val { "pe-chip active" } else { "pe-chip" },
                                    r#type: "button",
                                    onclick: move |_| markup_tool.set(val.to_string()),
                                    "{label}"
                                }
                            }
                            button {
                                class: "pe-chip",
                                r#type: "button",
                                onclick: move |_| {
                                    let _ = document::eval("if (window.__peEngine) window.__peEngine.clearInk();");
                                },
                                "Clear"
                            }
                        }
                        div { class: "pe-row",
                            for col in ["#38bdf8", "#f87171", "#facc15", "#34d399", "#ffffff", "#000000"] {
                                button {
                                    class: if markup_color() == col { "pe-swatch active" } else { "pe-swatch" },
                                    style: "background: {col};",
                                    r#type: "button",
                                    onclick: move |_| markup_color.set(col.to_string()),
                                }
                            }
                            input {
                                r#type: "range",
                                min: "2",
                                max: "28",
                                value: "{markup_size()}",
                                oninput: move |e| { if let Ok(v) = e.value().parse() { markup_size.set(v); } },
                            }
                        }
                    },
                    EditorTab::Pixelate => rsx! {
                        div { class: "pe-row",
                            for (val, label) in [("square", "Square"), ("round", "Round"), ("blur", "Blur")] {
                                button {
                                    class: if pixel_style() == val { "pe-chip active" } else { "pe-chip" },
                                    r#type: "button",
                                    onclick: move |_| pixel_style.set(val.to_string()),
                                    "{label}"
                                }
                            }
                            button {
                                class: "pe-chip",
                                r#type: "button",
                                onclick: move |_| {
                                    let _ = document::eval("if (window.__peEngine) window.__peEngine.clearInk();");
                                },
                                "Clear"
                            }
                        }
                        div { class: "pe-slider-row",
                            span { "Brush size {pixel_size()}" }
                            input {
                                r#type: "range",
                                min: "10",
                                max: "64",
                                value: "{pixel_size()}",
                                oninput: move |e| { if let Ok(v) = e.value().parse() { pixel_size.set(v); } },
                            }
                        }
                    },
                    EditorTab::Frame => rsx! {
                        div { class: "pe-row",
                            for (col, label) in [("#ffffff", "White"), ("#000000", "Black"), ("#1e293b", "Slate")] {
                                button {
                                    class: if state().frame_color == col { "pe-chip active" } else { "pe-chip" },
                                    r#type: "button",
                                    onclick: move |_| state.write().frame_color = col.to_string(),
                                    "{label}"
                                }
                            }
                            input {
                                class: "pe-input",
                                r#type: "text",
                                placeholder: "Watermark / date stamp…",
                                value: "{state().watermark_text}",
                                oninput: move |e| state.write().watermark_text = e.value(),
                            }
                        }
                        div { class: "pe-slider-row",
                            span { "Border {state().frame_size}px" }
                            input {
                                r#type: "range",
                                min: "0",
                                max: "48",
                                value: "{state().frame_size}",
                                oninput: move |e| { if let Ok(v) = e.value().parse() { state.write().frame_size = v; } },
                            }
                        }
                    },
                }
            }

            // Bottom Scrollable Tool Pill
            div { class: "pe-tool-pill",
                for (tab, label) in [
                    (EditorTab::Crop, "Crop"),
                    (EditorTab::Adjust, "Adjust"),
                    (EditorTab::Style, "Style"),
                    (EditorTab::Text, "Text"),
                    (EditorTab::Markup, "Markup"),
                    (EditorTab::Pixelate, "Pixelate"),
                    (EditorTab::Frame, "Frame"),
                ] {
                    button {
                        class: if active_tab() == tab { "pe-tab active" } else { "pe-tab" },
                        r#type: "button",
                        onclick: move |_| active_tab.set(tab),
                        "{label}"
                    }
                }
            }
        }
    }
}
