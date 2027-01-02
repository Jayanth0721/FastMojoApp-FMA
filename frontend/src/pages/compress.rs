use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

use crate::api::use_api_client;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[derive(Clone, Copy, PartialEq)]
enum CompressTab {
    Images,
    Pdf,
}

#[derive(Clone, PartialEq)]
struct ImageResult {
    name: String,
    out_name: String,
    original_bytes: u64,
    compressed_bytes: u64,
    width: u32,
    height: u32,
    data_url: String,
    mime: String,
}

#[derive(Clone, PartialEq)]
struct PdfResult {
    name: String,
    out_filename: String,
    pages: usize,
    original_bytes: u64,
    compressed_bytes: u64,
}

#[derive(Debug, Deserialize)]
struct JsCompressOutput {
    ok: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    data_url: String,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    mime: String,
}

#[derive(Debug, Serialize)]
struct JsCompressInput {
    data_url: String,
    quality: f64,
    max_width: u32,
    target_bytes: u64,
    mime: String,
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn saved_pct_label(orig: u64, comp: u64) -> (String, bool) {
    if orig == 0 {
        return ("0%".to_string(), true);
    }
    if comp < orig {
        let pct = ((orig - comp) as f64 / orig as f64) * 100.0;
        (format!("-{pct:.1}%"), true)
    } else {
        let pct = ((comp - orig) as f64 / orig as f64) * 100.0;
        (format!("+{pct:.1}%"), false)
    }
}

fn guess_image_mime(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".heic") || lower.ends_with(".heif") {
        "image/jpeg"
    } else {
        "image/jpeg"
    }
}

fn out_ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/webp" => "webp",
        "image/png" => "png",
        _ => "jpg",
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_compressed_name(original: &str, new_ext: &str) -> String {
    let stem = original
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(original);
    format!("{stem}_compressed.{new_ext}")
}

/// Blueprint isometric vice-press icon inspired by the user's reference image.
pub fn compress_iso_icon(size: u32) -> Element {
    rsx! {
        svg {
            view_box: "0 0 64 64",
            width: "{size}",
            height: "{size}",
            fill: "none",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            // Left vice jaw plate
            polygon { points: "6,24 14,19 14,43 6,48", fill: "#0e1522", stroke: "#94a3b8", stroke_width: "1.6" }
            rect { x: "2", y: "31", width: "4", height: "8", rx: "1", fill: "#0b0f16", stroke: "#64748b", stroke_width: "1.4" }
            circle { cx: "10", cy: "26", r: "1.1", fill: "#38bdf8" }
            circle { cx: "10", cy: "32", r: "1.1", fill: "#38bdf8" }
            circle { cx: "10", cy: "38", r: "1.1", fill: "#38bdf8" }
            // Right vice jaw plate
            polygon { points: "50,19 58,24 58,48 50,43", fill: "#0e1522", stroke: "#94a3b8", stroke_width: "1.6" }
            rect { x: "58", y: "31", width: "4", height: "8", rx: "1", fill: "#0b0f16", stroke: "#64748b", stroke_width: "1.4" }
            circle { cx: "54", cy: "29", r: "1.1", fill: "#38bdf8" }
            circle { cx: "54", cy: "35", r: "1.1", fill: "#38bdf8" }
            circle { cx: "54", cy: "41", r: "1.1", fill: "#38bdf8" }
            // Center stacked 3D slabs
            polygon { points: "19,38 32,45 45,38 45,42 32,49 19,42", fill: "#0b1220", stroke: "#94a3b8", stroke_width: "1.4" }
            polygon { points: "19,31 32,38 45,31 45,35 32,42 19,35", fill: "#0d1626", stroke: "#cbd5e1", stroke_width: "1.5" }
            polygon { points: "19,24 32,17 45,24 32,31", fill: "#132035", stroke: "#f8fafc", stroke_width: "1.7" }
            polygon { points: "19,24 32,31 32,35 19,28", fill: "#0e1726", stroke: "#f8fafc", stroke_width: "1.5" }
            polygon { points: "32,31 45,24 45,28 32,35", fill: "#0b1220", stroke: "#cbd5e1", stroke_width: "1.5" }
            // Top glowing cyan inward press arrow
            line { x1: "32", y1: "4", x2: "32", y2: "13", stroke: "#38bdf8", stroke_width: "2.4" }
            polyline { points: "26,9 32,14 38,9", stroke: "#38bdf8", stroke_width: "2.4" }
            // Bottom glowing cyan inward press arrow
            line { x1: "32", y1: "60", x2: "32", y2: "52", stroke: "#38bdf8", stroke_width: "2.4" }
            polyline { points: "26,56 32,51 38,56", stroke: "#38bdf8", stroke_width: "2.4" }
        }
    }
}

async fn run_canvas_compress(input: JsCompressInput) -> Result<JsCompressOutput, String> {
    let payload_json = serde_json::to_string(&input)
        .map_err(|e| format!("Serialize error: {e}"))?;
    let script = format!(
        r##"
        const cfg = {payload_json};
        try {{
            const img = new Image();
            await new Promise((resolve, reject) => {{
                img.onload = resolve;
                img.onerror = () => reject(new Error("Could not decode image"));
                img.src = cfg.data_url;
            }});
            let w = img.naturalWidth || img.width;
            let h = img.naturalHeight || img.height;
            if (cfg.max_width > 0 && w > cfg.max_width) {{
                const ratio = cfg.max_width / w;
                w = Math.round(cfg.max_width);
                h = Math.max(1, Math.round(h * ratio));
            }}
            const canvas = document.createElement("canvas");
            canvas.width = w;
            canvas.height = h;
            const ctx = canvas.getContext("2d");
            if (cfg.mime === "image/jpeg") {{
                ctx.fillStyle = "#ffffff";
                ctx.fillRect(0, 0, w, h);
            }}
            ctx.drawImage(img, 0, 0, w, h);

            const toDataUrl = (mime, q) => canvas.toDataURL(mime, q);
            const estBytes = (url) => {{
                const idx = url.indexOf(",");
                if (idx < 0) return 0;
                const b64 = url.slice(idx + 1);
                let pad = 0;
                if (b64.endsWith("==")) pad = 2;
                else if (b64.endsWith("=")) pad = 1;
                return Math.floor((b64.length * 3) / 4) - pad;
            }};

            let outMime = cfg.mime || "image/jpeg";
            if (cfg.target_bytes > 0 && outMime === "image/png") {{
                outMime = "image/webp";
            }}
            let outUrl = toDataUrl(outMime, cfg.quality);
            let outBytes = estBytes(outUrl);

            if (cfg.target_bytes > 0 && outBytes > cfg.target_bytes) {{
                let lo = 0.12;
                let hi = cfg.quality;
                let bestUrl = outUrl;
                let bestBytes = outBytes;
                for (let i = 0; i < 8; i++) {{
                    const mid = (lo + hi) / 2;
                    const candidate = toDataUrl(outMime, mid);
                    const sz = estBytes(candidate);
                    if (sz <= cfg.target_bytes) {{
                        bestUrl = candidate;
                        bestBytes = sz;
                        lo = mid;
                    }} else {{
                        bestUrl = candidate;
                        bestBytes = sz;
                        hi = mid;
                    }}
                }}
                outUrl = bestUrl;
                outBytes = bestBytes;
            }}

            dioxus.send(JSON.stringify({{
                ok: true,
                data_url: outUrl,
                bytes: outBytes,
                width: w,
                height: h,
                mime: outMime,
            }}));
        }} catch (err) {{
            dioxus.send(JSON.stringify({{
                ok: false,
                error: String(err && err.message ? err.message : err),
            }}));
        }}
        "##
    );
    let mut eval = document::eval(&script);
    let raw = eval
        .recv::<String>()
        .await
        .map_err(|e| format!("Bridge error: {e}"))?;
    serde_json::from_str::<JsCompressOutput>(&raw)
        .map_err(|e| format!("Invalid compressor response: {e}"))
}

fn trigger_download(data_url: &str, filename: &str) {
    let url_json = serde_json::to_string(data_url).unwrap_or_else(|_| "\"\"".to_string());
    let name_json = serde_json::to_string(filename).unwrap_or_else(|_| "\"compressed\"".to_string());
    let _ = document::eval(&format!(
        r#"
        const a = document.createElement("a");
        a.href = {url_json};
        a.download = {name_json};
        document.body.appendChild(a);
        a.click();
        a.remove();
        "#
    ));
}

#[component]
fn CompressBatchItem(
    res: ImageResult,
    pct_text: String,
    dl_url: String,
    smaller: bool,
) -> Element {
    rsx! {
        div { class: "compress-batch-item",
            div { class: "compress-batch-item-info",
                strong { "{res.name}" }
                span { class: "compress-batch-item-stats",
                    "{format_bytes(res.original_bytes)} → {format_bytes(res.compressed_bytes)}"
                    span { class: if smaller { "compress-badge is-good" } else { "compress-badge" }, "{pct_text}" }
                }
            }
            button {
                class: "btn btn-primary btn-sm",
                onclick: move |_| trigger_download(&dl_url, &res.out_name),
                Icon { kind: IconKind::Download, size: 14 }
                span { "Download" }
            }
        }
    }
}

#[component]
pub fn Compress() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut active_tab = use_signal(|| CompressTab::Images);

    // Image state
    let mut img_preset = use_signal(|| 78u32); // 90 | 78 | 60
    let mut img_max_width = use_signal(|| 0u32); // 0 = Original | 1920 | 1280
    let mut img_target_bytes = use_signal(|| 0u64); // 0 = Off | 512000 | 1048576
    let mut img_busy = use_signal(|| false);
    let mut img_result = use_signal(|| Option::<ImageResult>::None);
    let mut img_source = use_signal(|| Option::<(String, String, u64, String)>::None); // (name, mime, bytes, data_url) — original for comparison
    // Batch queue
    let mut img_queue = use_signal(|| Vec::<(String, String, u64, String)>::new()); // (name, mime, bytes, data_url)
    let mut img_batch_results = use_signal(|| Vec::<ImageResult>::new());
    let mut img_overall_progress = use_signal(|| 0u32); // 0-100
    let mut img_comparison = use_signal(|| 50f64); // before/after slider 0-100
    let mut img_error = use_signal(String::new);

    // PDF state
    let mut pdf_password = use_signal(String::new);
    let mut pdf_out_name = use_signal(String::new);
    let mut pdf_preset = use_signal(|| "balanced".to_string());
    let mut pdf_target_kb = use_signal(|| Option::<u64>::None);
    let mut pdf_busy = use_signal(|| false);
    let mut pdf_result = use_signal(|| Option::<PdfResult>::None);
    let mut pdf_error = use_signal(String::new);
    let mut pdf_source = use_signal(|| Option::<(String, Vec<u8>)>::None);

    let mut run_image_compression = move || {
        let q = img_queue.read().clone();
        if q.is_empty() {
            return;
        }
        img_busy.set(true);
        img_error.set(String::new());
        img_result.set(None);
        img_source.set(None);
        spawn(async move {
            let total = q.len();
            let mut done = 0usize;
            let mut current_queue = q.clone();
            while !current_queue.is_empty() {
                let (name, mime, orig_bytes, data_url) = current_queue.remove(0);
                let data_url_for_source = data_url.clone();
                let quality = (img_preset() as f64) / 100.0;
                let max_width = img_max_width();
                let target_bytes = img_target_bytes();
                match run_canvas_compress(JsCompressInput {
                    data_url,
                    quality,
                    max_width,
                    target_bytes,
                    mime: mime.clone(),
                })
                .await
                {
                    Ok(out) if out.ok => {
                        let ext = out_ext_for_mime(&out.mime);
                        let out_name = build_compressed_name(&name, ext);
                        let result = ImageResult {
                            name: name.clone(),
                            out_name,
                            original_bytes: orig_bytes,
                            compressed_bytes: out.bytes,
                            width: out.width,
                            height: out.height,
                            data_url: out.data_url,
                            mime: out.mime,
                        };
                        img_source.set(Some((name, mime, orig_bytes, data_url_for_source)));
                        img_result.set(Some(result.clone()));
                        let mut results = img_batch_results.read().clone();
                        results.push(result);
                        img_batch_results.set(results);
                        done += 1;
                        img_overall_progress.set(if total > 0 { (done as u32 * 100) / total as u32 } else { 0 });
                    }
                    Ok(out) => {
                        img_error.set(format!("{}: {}", name, out.error));
                    }
                    Err(err) => {
                        img_error.set(format!("{}: {}", name, err));
                    }
                }
            }
            img_queue.set(Vec::new());
            img_busy.set(false);
            img_overall_progress.set(100);
            toast.success("Batch compression complete");
        });
    };

    let api_pdf = api.clone();
    let mut run_pdf_compression = move || {
        let Some((name, bytes)) = pdf_source() else {
            return;
        };
        let password = pdf_password();
        let out_name = pdf_out_name();
        let preset = pdf_preset();
        let target_kb = pdf_target_kb();
        let api_c = api_pdf.clone();
        pdf_busy.set(true);
        pdf_error.set(String::new());
        pdf_result.set(None);
        spawn(async move {
            match api_c.pdf_compress(&name, bytes, &password, &out_name, &preset, target_kb).await {
                Ok(resp) if resp.success => {
                    let out_filename = resp.filename.unwrap_or_default();
                    pdf_result.set(Some(PdfResult {
                        name,
                        out_filename,
                        pages: resp.pages.unwrap_or(0),
                        original_bytes: resp.original_bytes.unwrap_or(0),
                        compressed_bytes: resp.compressed_bytes.unwrap_or(0),
                    }));
                    toast.success("PDF compressed successfully");
                }
                Ok(resp) => {
                    pdf_error.set(resp.error.unwrap_or_else(|| "Compression failed".to_string()));
                }
                Err(err) => {
                    pdf_error.set(err);
                }
            }
            pdf_busy.set(false);
        });
    };

    let handoff = use_context::<crate::app::HandoffState>();

    let api_for_handoff = api.clone();

    // Load pre-selected files from handoff (Compress shortcut from media/files multi-select)
    use_effect(move || {
        let mut handoff_c = handoff.clone();
        let api_c = api_for_handoff.clone();
        spawn(async move {
            let paths = handoff_c.pending.read().compress_paths.clone();
            if let Some(paths) = paths {
                if !paths.is_empty() {
                    let mut queue = Vec::new();
                    for path in paths {
                        let name = path
                            .rsplit(|c| c == '/' || c == '\\')
                            .next()
                            .unwrap_or(&path)
                            .to_string();
                        let mime = guess_image_mime(&name).to_string();
                        match api_c.fs_fetch_bytes(&path).await {
                            Ok(bytes) => {
                                let size = bytes.len() as u64;
                                let b64 = base64_encode(&bytes);
                                let src_mime = mime.clone();
                                let data_url = format!("data:{src_mime};base64,{b64}");
                                queue.push((name, src_mime, size, data_url));
                            }
                            Err(e) => {
                                let _ = e;
                            }
                        }
                    }
                    if !queue.is_empty() {
                        img_queue.set(queue.clone());
                        if let Some((name, mime, size, data_url)) = queue.first().cloned() {
                            img_source.set(Some((name, mime, size, data_url)));
                        }
                    }
                }
                handoff_c.pending.set(crate::app::PendingHandoff::default());
            }
        });
    });

    let batch_items = use_memo(move || {
        if img_batch_results.read().is_empty() {
            Vec::<(ImageResult, String, String, bool)>::new()
        } else {
            img_batch_results.read().iter().map(|res| {
                let (pct, sm) = saved_pct_label(res.original_bytes, res.compressed_bytes);
                (res.clone(), pct, res.data_url.clone(), sm)
            }).collect()
        }
    });

    let batch_data = batch_items.read().clone();

    rsx! {
        div { class: "page-shell compress-page",
            div { class: "compress-hero",
                div { class: "compress-hero-icon",
                    { compress_iso_icon(54) }
                }
                div { class: "compress-hero-copy",
                    h1 { "Compress" }
                    p { "Shrink images & PDFs with crisp visual quality — offline on device." }
                }
            }

            div { class: "compress-tabs",
                button {
                    class: if active_tab() == CompressTab::Images { "compress-tab active" } else { "compress-tab" },
                    onclick: move |_| active_tab.set(CompressTab::Images),
                    Icon { kind: IconKind::Image, size: 16 }
                    span { "Images" }
                }
                button {
                    class: if active_tab() == CompressTab::Pdf { "compress-tab active" } else { "compress-tab" },
                    onclick: move |_| active_tab.set(CompressTab::Pdf),
                    Icon { kind: IconKind::File, size: 16 }
                    span { "PDF" }
                }
            }

            if active_tab() == CompressTab::Images {
                div { class: "compress-card",
                    label { class: "compress-drop",
                        input {
                            r#type: "file",
                            accept: "image/*,.jpg,.jpeg,.png,.webp,.heic,.heif",
                            multiple: true,
                            onchange: move |evt| {
                                let files = evt.files();
                                if files.len() > 0 {
                                    img_error.set(String::new());
                                    img_result.set(None);
                                    img_source.set(None);
                                    let mut files_to_read = Vec::new();
                                    for i in 0..files.len() {
                                        if let Some(f) = files.get(i) {
                                            files_to_read.push(f.clone());
                                        }
                                    }
                                    spawn(async move {
                                        let mut new_queue = Vec::new();
                                        for file in files_to_read {
                                            let name = file.name();
                                            let mime = guess_image_mime(&name).to_string();
                                            match file.read_bytes().await {
                                                Ok(data) => {
                                                    let bytes = data.to_vec();
                                                    let size = bytes.len() as u64;
                                                    let b64 = base64_encode(&bytes);
                                                    let src_mime = mime.clone();
                                                    let data_url = format!("data:{src_mime};base64,{b64}");
                                                    new_queue.push((name, src_mime, size, data_url));
                                                }
                                                Err(err) => {
                                                    let _ = err;
                                                }
                                            }
                                        }
                                        if !new_queue.is_empty() {
                                            let mut q = img_queue.read().clone();
                                            q.extend(new_queue);
                                            img_queue.set(q);
                                        }
                                    });
                                }
                            },
                        }
                        Icon { kind: IconKind::Upload, size: 24 }
                        if let Some((name, _, size, _)) = img_source() {
                            strong { "{name}" }
                            span { class: "compress-drop-sub", "{format_bytes(size)} · Tap to change image" }
                        } else if img_queue.read().is_empty() {
                            strong { "Pick an image to compress" }
                            span { class: "compress-drop-sub", "JPG, PNG, WebP, HEIC · 100% offline · Multi-select supported" }
                        } else {
                            strong { "{img_queue.read().len()} images queued" }
                            span { class: "compress-drop-sub", "Tap Compress Image to start batch" }
                        }
                    }

                    div { class: "compress-controls",
                        div { class: "compress-group",
                            span { class: "compress-label", "Quality Preset" }
                            div { class: "compress-pills",
                                for (val, label) in [(90u32, "Max Quality 90%"), (78u32, "Balanced 78%"), (60u32, "Compact 60%")] {
                                    button {
                                        class: if img_preset() == val { "compress-pill active" } else { "compress-pill" },
                                        onclick: move |_| img_preset.set(val),
                                        "{label}"
                                    }
                                }
                            }
                        }
                        div { class: "compress-group",
                            span { class: "compress-label", "Target Size" }
                            div { class: "compress-pills",
                                for (val, label) in [(0u64, "Off"), (512_000u64, "< 500 KB"), (1_048_576u64, "< 1 MB")] {
                                    button {
                                        class: if img_target_bytes() == val { "compress-pill active" } else { "compress-pill" },
                                        onclick: move |_| img_target_bytes.set(val),
                                        "{label}"
                                    }
                                }
                            }
                        }
                        div { class: "compress-group",
                            span { class: "compress-label", "Max Width" }
                            div { class: "compress-pills",
                                for (val, label) in [(0u32, "Original"), (1920u32, "1920 px"), (1280u32, "1280 px")] {
                                    button {
                                        class: if img_max_width() == val { "compress-pill active" } else { "compress-pill" },
                                        onclick: move |_| img_max_width.set(val),
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }

                    button {
                        class: "btn btn-primary compress-submit",
                        disabled: img_queue.read().is_empty() || img_busy(),
                        onclick: move |_| run_image_compression(),
                        if img_busy() {
                            "Compressing..."
                        } else {
                            "Compress Image"
                        }
                    }

                    if !img_error().is_empty() {
                        div { class: "compress-error", "{img_error()}" }
                    }

                    // Batch progress bar
                    if img_busy() {
                        div { class: "compress-progress",
                            div { class: "compress-progress-label",
                                span { "Compressing batch…" }
                                span { class: "compress-progress-pct", "{img_overall_progress()}%" }
                            }
                            div { class: "compress-progress-bar",
                                div { class: "compress-progress-fill", style: "width: {img_overall_progress()}%" }
                            }
                        }
                    }

                    // Before / After visual comparison card (live slider)
                    if let (Some(res), Some((_, _, _, orig_data_url))) = (img_result(), img_source()) {
                        {
                            let (pct_text, smaller) = saved_pct_label(res.original_bytes, res.compressed_bytes);
                            let dl_url = res.data_url.clone();
                            let dl_name = res.out_name.clone();
                            let orig_url = orig_data_url.clone();
                            let slider = img_comparison();
                            rsx! {
                                div { class: "compress-result",
                                    div { class: "compress-result-stats",
                                        strong { "{format_bytes(res.original_bytes)} → {format_bytes(res.compressed_bytes)}" }
                                        span {
                                            class: if smaller { "compress-badge is-good" } else { "compress-badge" },
                                            "{pct_text}"
                                        }
                                        span { class: "compress-meta", "{res.width}×{res.height} · {res.mime}" }
                                    }
                                    div { class: "compress-comparison",
                                        div { class: "compress-comparison-labels",
                                            span { class: "compress-label-before", "Before" }
                                            span { class: "compress-slider-val", "{slider as u32}%" }
                                            span { class: "compress-label-after", "After" }
                                        }
                                        div { class: "compress-comparison-container",
                                            div { class: "compress-comparison-before",
                                                img { class: "compress-preview", src: "{orig_url}", alt: "Before" }
                                            }
                                            div { class: "compress-comparison-after", style: "width: {slider}%",
                                                img { class: "compress-preview", src: "{dl_url}", alt: "After" }
                                            }
                                            div { class: "compress-comparison-slider", style: "left: {slider}%",
                                                div { class: "compress-comparison-handle" }
                                            }
                                        }
                                        input {
                                            r#type: "range",
                                            min: "0",
                                            max: "100",
                                            value: "{slider}",
                                            class: "compress-slider-input",
                                            oninput: move |e| {
                                                if let Ok(v) = e.value().parse::<f64>() {
                                                    img_comparison.set(v);
                                                }
                                            },
                                        }
                                    }
                                    button {
                                        class: "btn btn-primary",
                                        onclick: move |_| trigger_download(&dl_url, &dl_name),
                                        Icon { kind: IconKind::Download, size: 16 }
                                        span { "Download {dl_name}" }
                                    }
                                }
                            }
                        }
                    }

                    // Batch results history
                    if !batch_data.is_empty() {
                        div { class: "compress-batch-history",
                            h4 { "Batch results" }
                            div { class: "compress-batch-list",
                                for (res, pct_text, dl_url, smaller) in batch_data.iter() {
                                    CompressBatchItem {
                                        res: res.clone(),
                                        pct_text: pct_text.clone(),
                                        dl_url: dl_url.clone(),
                                        smaller: *smaller,
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                div { class: "compress-card",
                    label { class: "compress-drop",
                        input {
                            r#type: "file",
                            accept: ".pdf,application/pdf",
                            onchange: move |evt| {
                                let files = evt.files();
                                if let Some(file) = files.into_iter().next() {
                                    let name = file.name();
                                    pdf_error.set(String::new());
                                    pdf_result.set(None);
                                    spawn(async move {
                                        match file.read_bytes().await {
                                            Ok(data) => {
                                                let bytes = data.to_vec();
                                                pdf_source.set(Some((name, bytes)));
                                            }
                                            Err(err) => {
                                                pdf_error.set(format!("Could not read PDF: {err}"));
                                            }
                                        }
                                    });
                                }
                            },
                        }
                        Icon { kind: IconKind::Upload, size: 24 }
                        if let Some((name, bytes)) = pdf_source() {
                            strong { "{name}" }
                            span { class: "compress-drop-sub", "{format_bytes(bytes.len() as u64)} · Tap to change PDF" }
                        } else {
                            strong { "Pick a PDF to compress" }
                            span { class: "compress-drop-sub", "Uses local FastMojo PDF optimizer" }
                        }
                    }

                    div { class: "compress-controls",
                        div { class: "compress-group",
                            span { class: "compress-label", "Output Filename (optional)" }
                            input {
                                class: "compress-input",
                                r#type: "text",
                                placeholder: "e.g. report_small.pdf",
                                value: "{pdf_out_name()}",
                                oninput: move |e| pdf_out_name.set(e.value()),
                            }
                        }
                        div { class: "compress-group",
                            span { class: "compress-label", "PDF Password (if locked)" }
                            input {
                                class: "compress-input",
                                r#type: "password",
                                placeholder: "Leave blank if unprotected",
                                value: "{pdf_password()}",
                                oninput: move |e| pdf_password.set(e.value()),
                            }
                        }
                        div { class: "compress-group",
                            span { class: "compress-label", "Quality Preset" }
                            div { class: "compress-pills",
                                for (val, label) in [("print", "Print (300 DPI)"), ("balanced", "Balanced"), ("smallest", "Smallest")] {
                                    button {
                                        class: if pdf_preset() == val { "compress-pill active" } else { "compress-pill" },
                                        onclick: move |_| pdf_preset.set(val.to_string()),
                                        "{label}"
                                    }
                                }
                            }
                        }
                        div { class: "compress-group",
                            span { class: "compress-label", "Target Size" }
                            div { class: "compress-pills",
                                for (val, label) in [(None, "Off"), (Some(512_000u64), "< 500 KB"), (Some(1_048_576u64), "< 1 MB"), (Some(5_242_880u64), "< 5 MB")] {
                                    button {
                                        class: if pdf_target_kb() == val { "compress-pill active" } else { "compress-pill" },
                                        onclick: move |_| pdf_target_kb.set(val),
                                        match val {
                                            Some(kb) => format!("< {} KB", kb / 1024),
                                            None => "Off".to_string(),
                                        }
                                    }
                                }
                            }
                        }
                    }

                    button {
                        class: "btn btn-primary compress-submit",
                        disabled: pdf_source().is_none() || pdf_busy(),
                        onclick: move |_| run_pdf_compression(),
                        if pdf_busy() {
                            "Compressing PDF..."
                        } else {
                            "Compress PDF"
                        }
                    }

                    if !pdf_error().is_empty() {
                        div { class: "compress-error", "{pdf_error()}" }
                    }

                    if let Some(res) = pdf_result() {
                        {
                            let (pct_text, smaller) = saved_pct_label(res.original_bytes, res.compressed_bytes);
                            let dl_url = api.convert_download_url(&res.out_filename);
                            let dl_name = res.out_filename.clone();
                            rsx! {
                                div { class: "compress-result",
                                    div { class: "compress-result-stats",
                                        strong { "{format_bytes(res.original_bytes)} → {format_bytes(res.compressed_bytes)}" }
                                        span {
                                            class: if smaller { "compress-badge is-good" } else { "compress-badge" },
                                            "{pct_text}"
                                        }
                                        span { class: "compress-meta", "{res.pages} pages · Saved to Converted" }
                                    }
                                    button {
                                        class: "btn btn-primary",
                                        onclick: move |_| trigger_download(&dl_url, &dl_name),
                                        Icon { kind: IconKind::Download, size: 16 }
                                        span { "Download {res.out_filename}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
