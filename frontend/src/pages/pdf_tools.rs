//! Acrobat-style PDF Studio components:
//! 1. ScanToPdfPanel     - Multi-image combine into 1 PDF with Scan B&W/Contrast Enhance
//! 2. OrganizePageNumPanel - Merge 2+ PDFs, Split/Extract/Rotate, Page Numbers & Watermark
//! 3. SignAnnotatePanel  - Interactive HTML5 Canvas Signature Pad, Image Stamp, & Text Edit
//! 4. OcrPanel           - Offline OCR (Windows WinRT / Tesseract) -> TXT, DOCX, Searchable PDF

use dioxus::html::FileData;
use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::{HandoffState, PendingHandoff, Route};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

#[derive(Clone)]
struct NamedBytes {
    name: String,
    bytes: Vec<u8>,
}

/// Read selected files into in-memory `(filename, bytes)` vectors.
async fn read_file_list(files: Vec<FileData>) -> Vec<NamedBytes> {
    let mut out = Vec::new();
    for f in files {
        if let Ok(b) = f.read_bytes().await {
            out.push(NamedBytes {
                name: f.name(),
                bytes: b.to_vec(),
            });
        }
    }
    out
}

#[component]
pub fn ScanToPdfPanel(on_complete: EventHandler<String>) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let mut images = use_signal(Vec::<NamedBytes>::new);
    let mut scan_enhance = use_signal(|| true);
    let mut page_size = use_signal(|| "a4".to_string());
    let mut output_name = use_signal(|| "Scanned_Document".to_string());
    let mut busy = use_signal(|| false);
    let mut result_file = use_signal(|| None::<(String, usize)>);

    rsx! {
        div { class: "pdf-tool-panel",
            div { class: "panel-header-row",
                div { class: "panel-title-with-count",
                    h2 { "Scan & Multi-Image to PDF" }
                    if !images.read().is_empty() {
                        span { class: "queue-count-badge", "{images.read().len()} image(s)" }
                    }
                }
                if !images.read().is_empty() {
                    button {
                        class: "btn-ghost sm danger",
                        disabled: busy(),
                        onclick: move |_| {
                            images.set(Vec::new());
                            result_file.set(None);
                        },
                        Icon { kind: IconKind::Trash, size: 14 }
                        span { "Clear Images" }
                    }
                }
            }

            label { class: "file-drop",
                input {
                    class: "sr-only",
                    r#type: "file",
                    multiple: true,
                    accept: "image/*,.png,.jpg,.jpeg,.webp,.bmp,.tiff",
                    onchange: move |e| {
                        let files = e.files();
                        spawn(async move {
                            let loaded = read_file_list(files).await;
                            if !loaded.is_empty() {
                                images.with_mut(|list| list.extend(loaded));
                                result_file.set(None);
                            }
                        });
                    },
                }
                span { class: "file-drop-icon",
                    Icon { kind: IconKind::Camera, size: 28 }
                }
                strong { "Select or drop multiple photos / scans to combine into one PDF" }
                span { class: "file-drop-subtext", "Supports PNG, JPG, WEBP, BMP, TIFF — reorder pages below" }
            }

            div { class: "pdf-controls-grid",
                div { class: "pdf-field",
                    label { class: "label", "Output PDF Filename" }
                    input {
                        class: "input",
                        value: "{output_name}",
                        oninput: move |e| output_name.set(e.value()),
                        placeholder: "Scanned_Document",
                    }
                }
                div { class: "pdf-field",
                    label { class: "label", "Page Size" }
                    div { class: "segmented-control compact",
                        for &(val, lbl) in &[("a4", "A4"), ("letter", "Letter"), ("auto", "Original Size")] {
                            button {
                                key: "{val}",
                                class: if page_size() == val { "selected" } else { "" },
                                onclick: move |_| page_size.set(val.to_string()),
                                "{lbl}"
                            }
                        }
                    }
                }
                div { class: "pdf-field",
                    label { class: "label", "Scan Cleanup Filter" }
                    label { class: "pdf-toggle-check",
                        input {
                            r#type: "checkbox",
                            checked: scan_enhance(),
                            onchange: move |e| scan_enhance.set(e.checked()),
                        }
                        span { "Enhance Document Scan (High Contrast & Crisp Text)" }
                    }
                }
            }

            if !images.read().is_empty() {
                div { class: "pdf-file-list",
                    for (idx, item) in images.read().iter().enumerate() {
                        div { key: "{item.name}-{idx}", class: "pdf-list-row",
                            span { class: "queue-idx", "#{idx + 1}" }
                            Icon { kind: IconKind::Image, size: 15 }
                            span { class: "pdf-row-name", "{item.name}" }
                            span { class: "pdf-row-meta", "{item.bytes.len() / 1024} KB" }
                            div { class: "pdf-row-btns",
                                if idx > 0 {
                                    button {
                                        class: "icon-button xs",
                                        title: "Move Up",
                                        onclick: move |_| images.with_mut(|l| l.swap(idx, idx - 1)),
                                        Icon { kind: IconKind::ArrowUp, size: 12 }
                                    }
                                }
                                if idx + 1 < images.read().len() {
                                    button {
                                        class: "icon-button xs",
                                        title: "Move Down",
                                        onclick: move |_| images.with_mut(|l| l.swap(idx, idx + 1)),
                                        Icon { kind: IconKind::ArrowDown, size: 12 }
                                    }
                                }
                                button {
                                    class: "icon-button xs danger",
                                    title: "Remove",
                                    onclick: move |_| { images.with_mut(|l| { l.remove(idx); }); },
                                    Icon { kind: IconKind::Close, size: 12 }
                                }
                            }
                        }
                    }
                }
            }

            div { class: "pdf-action-footer",
                button {
                    class: "btn-primary",
                    disabled: busy() || images.read().is_empty(),
                    onclick: {
                        let api = api.clone();
                        move |_| {
                            let api = api.clone();
                            let payload: Vec<(String, Vec<u8>)> = images
                                .read()
                                .iter()
                                .map(|i| (i.name.clone(), i.bytes.clone()))
                                .collect();
                            let enh = scan_enhance();
                            let ps = page_size();
                            let out = output_name();
                            busy.set(true);
                            spawn(async move {
                                match api.pdf_images_to_pdf(payload, enh, &ps, &out).await {
                                    Ok(res) if res.success => {
                                        let fname = res.filename.unwrap_or_else(|| "Scanned.pdf".to_string());
                                        let pg = res.pages.unwrap_or(1);
                                        result_file.set(Some((fname.clone(), pg)));
                                        toast.success(format!("Created PDF ({pg} pages): {fname}"));
                                        on_complete.call(fname);
                                    }
                                    Ok(res) => toast.error(res.error.unwrap_or_else(|| "Failed to build PDF".to_string())),
                                    Err(e) => toast.error(e),
                                }
                                busy.set(false);
                            });
                        }
                    },
                    Icon { kind: IconKind::File, size: 16 }
                    span {
                        if busy() { "Building PDF…" }
                        else if scan_enhance() { "Enhance Scans & Build PDF" }
                        else { "Combine Images to PDF" }
                    }
                }

                if let Some((ref fname, pg)) = *result_file.read() {
                    a {
                        class: "dl-btn button sm",
                        href: "{api.convert_download_url(fname)}",
                        download: "{fname}",
                        Icon { kind: IconKind::Download, size: 14 }
                        span { "Download {fname} ({pg}p)" }
                    }
                }
            }
        }
    }
}

#[component]
pub fn OrganizePageNumPanel(
    on_complete: EventHandler<String>,
    #[props(default)] external_pdf: Option<(String, Vec<u8>)>,
    #[props(default)] external_pages: Option<usize>,
) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    // Merge PDFs state
    let mut merge_list = use_signal(Vec::<NamedBytes>::new);
    let mut merge_name = use_signal(|| "Merged_Document".to_string());
    let mut merge_busy = use_signal(|| false);

    // Single PDF Organize / Numbering / Watermark state
    let mut active_pdf = use_signal(|| None::<NamedBytes>);
    let mut page_count = use_signal(|| external_pages.unwrap_or(0));
    let mut pages_spec = use_signal(String::new);
    let mut rotate_deg = use_signal(|| 0i32);

    let mut num_pos = use_signal(|| "bottom-center".to_string());
    let mut num_tpl = use_signal(|| "Page {n} of {total}".to_string());
    let mut num_start = use_signal(|| 1i32);
    let mut watermark_txt = use_signal(String::new);
    let mut edit_busy = use_signal(|| false);

    use_effect(use_reactive((&external_pdf, &external_pages), move |(ext_opt, pg_opt)| {
        if let Some((name, bytes)) = ext_opt {
            let doc = NamedBytes { name: name.clone(), bytes };
            active_pdf.set(Some(doc.clone()));
            if let Some(p) = pg_opt {
                page_count.set(p);
            }
            if merge_list.read().is_empty() {
                merge_list.set(vec![doc]);
            }
        }
    }));

    rsx! {
        div { class: "pdf-tool-panel",
            // Section 1: Merge 2+ PDFs
            div { class: "pdf-subcard",
                div { class: "panel-header-row",
                    div { class: "panel-title-with-count",
                        h2 { "1. Merge Multiple PDFs" }
                        if !merge_list.read().is_empty() {
                            span { class: "queue-count-badge", "{merge_list.read().len()} file(s)" }
                        }
                    }
                    if !merge_list.read().is_empty() {
                        button {
                            class: "btn-ghost sm danger",
                            onclick: move |_| merge_list.set(Vec::new()),
                            "Clear"
                        }
                    }
                }

                div { class: "pdf-inline-row",
                    label { class: "button secondary sm",
                        input {
                            class: "sr-only",
                            r#type: "file",
                            multiple: true,
                            accept: ".pdf",
                            onchange: move |e| {
                                let files = e.files();
                                spawn(async move {
                                    let loaded = read_file_list(files).await;
                                    if !loaded.is_empty() {
                                        merge_list.with_mut(|l| l.extend(loaded));
                                    }
                                });
                            },
                        }
                        Icon { kind: IconKind::Plus, size: 14 }
                        span { "Add PDF Files" }
                    }
                    input {
                        class: "input",
                        style: "max-width: 240px;",
                        value: "{merge_name}",
                        oninput: move |e| merge_name.set(e.value()),
                        placeholder: "Merged_Document",
                    }
                    button {
                        class: "btn-primary",
                        disabled: merge_busy() || merge_list.read().len() < 2,
                        onclick: {
                            let api = api.clone();
                            move |_| {
                                let api = api.clone();
                                let payload: Vec<(String, Vec<u8>)> = merge_list
                                    .read()
                                    .iter()
                                    .map(|i| (i.name.clone(), i.bytes.clone()))
                                    .collect();
                                let out = merge_name();
                                merge_busy.set(true);
                                spawn(async move {
                                    match api.pdf_merge(payload, &out).await {
                                        Ok(res) if res.success => {
                                            let fname = res.filename.unwrap_or_else(|| "Merged.pdf".to_string());
                                            toast.success(format!("Merged into {fname}"));
                                            on_complete.call(fname);
                                        }
                                        Ok(res) => toast.error(res.error.unwrap_or_else(|| "Merge failed".to_string())),
                                        Err(e) => toast.error(e),
                                    }
                                    merge_busy.set(false);
                                });
                            }
                        },
                        Icon { kind: IconKind::Layers, size: 15 }
                        span { if merge_busy() { "Merging…" } else { "Merge PDFs" } }
                    }
                }

                if !merge_list.read().is_empty() {
                    div { class: "pdf-file-list",
                        for (idx, item) in merge_list.read().iter().enumerate() {
                            div { key: "{item.name}-{idx}", class: "pdf-list-row",
                                span { class: "queue-idx", "#{idx + 1}" }
                                Icon { kind: IconKind::File, size: 15 }
                                span { class: "pdf-row-name", "{item.name}" }
                                div { class: "pdf-row-btns",
                                    if idx > 0 {
                                        button {
                                            class: "icon-button xs",
                                            onclick: move |_| merge_list.with_mut(|l| l.swap(idx, idx - 1)),
                                            Icon { kind: IconKind::ArrowUp, size: 12 }
                                        }
                                    }
                                    if idx + 1 < merge_list.read().len() {
                                        button {
                                            class: "icon-button xs",
                                            onclick: move |_| merge_list.with_mut(|l| l.swap(idx, idx + 1)),
                                            Icon { kind: IconKind::ArrowDown, size: 12 }
                                        }
                                    }
                                    button {
                                        class: "icon-button xs danger",
                                        onclick: move |_| { merge_list.with_mut(|l| { l.remove(idx); }); },
                                        Icon { kind: IconKind::Close, size: 12 }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Section 2: Split / Reorder / Rotate & Add Page Numbers / Watermark
            div { class: "pdf-subcard",
                div { class: "panel-header-row",
                    div { class: "panel-title-with-count",
                        h2 { "2. Split, Rotate, Add Page Numbers & Watermark" }
                        if page_count() > 0 {
                            span { class: "queue-count-badge", "{page_count()} pages" }
                        }
                    }
                    label { class: "button secondary sm",
                        input {
                            class: "sr-only",
                            r#type: "file",
                            accept: ".pdf",
                            onchange: {
                                let api = api.clone();
                                move |e| {
                                    let api = api.clone();
                                    if let Some(f) = e.files().into_iter().next() {
                                        spawn(async move {
                                            if let Ok(b) = f.read_bytes().await {
                                                let bytes = b.to_vec();
                                                let fname = f.name();
                                                if let Ok(info) = api.pdf_inspect(&fname, bytes.clone()).await {
                                                    if info.success {
                                                        page_count.set(info.page_count);
                                                    }
                                                }
                                                active_pdf.set(Some(NamedBytes { name: fname, bytes }));
                                            }
                                        });
                                    }
                                }
                            },
                        }
                        Icon { kind: IconKind::Upload, size: 14 }
                        span {
                            if let Some(ref p) = *active_pdf.read() { "PDF: {p.name}" } else { "Select Target PDF" }
                        }
                    }
                }

                div { class: "pdf-two-cols",
                    div { class: "pdf-op-box",
                        h3 { "Split / Extract / Rotate Pages" }
                        div { class: "pdf-field",
                            label { class: "label", "Page Range (blank = all pages, e.g. 1-3, 5)" }
                            input {
                                class: "input",
                                value: "{pages_spec}",
                                oninput: move |e| pages_spec.set(e.value()),
                                placeholder: "e.g. 1-3, 5 or leave blank for all",
                            }
                        }
                        div { class: "pdf-field",
                            label { class: "label", "Rotate Selected Pages" }
                            div { class: "segmented-control compact",
                                for deg in [0, 90, 180, 270] {
                                    button {
                                        key: "{deg}",
                                        class: if rotate_deg() == deg { "selected" } else { "" },
                                        onclick: move |_| rotate_deg.set(deg),
                                        "{deg}°"
                                    }
                                }
                            }
                        }
                        button {
                            class: "button primary sm",
                            disabled: edit_busy() || active_pdf.read().is_none(),
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let Some(doc) = active_pdf.read().clone() else { return; };
                                    let api = api.clone();
                                    let spec = pages_spec();
                                    let rot = rotate_deg();
                                    edit_busy.set(true);
                                    spawn(async move {
                                        match api.pdf_organize(&doc.name, doc.bytes, &spec, rot, "").await {
                                            Ok(res) if res.success => {
                                                let fname = res.filename.unwrap_or_else(|| "edited.pdf".to_string());
                                                toast.success(format!("Saved organized PDF: {fname}"));
                                                on_complete.call(fname);
                                            }
                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Failed".to_string())),
                                            Err(e) => toast.error(e),
                                        }
                                        edit_busy.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Rotate, size: 14 }
                            span { "Apply Split / Rotate" }
                        }
                    }

                    div { class: "pdf-op-box",
                        h3 { "Page Numbers & Watermark Stamp" }
                        div { class: "pdf-inline-grid",
                            div { class: "pdf-field",
                                label { class: "label", "Position" }
                                select {
                                    class: "input",
                                    value: "{num_pos}",
                                    onchange: move |e| num_pos.set(e.value()),
                                    option { value: "bottom-center", "Bottom Center" }
                                    option { value: "bottom-right", "Bottom Right" }
                                    option { value: "bottom-left", "Bottom Left" }
                                    option { value: "top-center", "Top Center" }
                                    option { value: "top-right", "Top Right" }
                                }
                            }
                            div { class: "pdf-field",
                                label { class: "label", "Format Template" }
                                select {
                                    class: "input",
                                    value: "{num_tpl}",
                                    onchange: move |e| num_tpl.set(e.value()),
                                    option { value: "Page {{n}} of {{total}}", "Page 1 of N" }
                                    option { value: "{{n}} / {{total}}", "1 / N" }
                                    option { value: "{{n}}", "1, 2, 3" }
                                    option { value: "- {{n}} -", "- 1 -" }
                                }
                            }
                            div { class: "pdf-field",
                                label { class: "label", "Start At" }
                                input {
                                    class: "input",
                                    r#type: "number",
                                    value: "{num_start}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<i32>() { num_start.set(v.max(1)); }
                                    },
                                }
                            }
                        }
                        div { class: "pdf-field",
                            label { class: "label", "Optional Diagonal Watermark" }
                            input {
                                class: "input",
                                value: "{watermark_txt}",
                                oninput: move |e| watermark_txt.set(e.value()),
                                placeholder: "e.g. CONFIDENTIAL or DRAFT",
                            }
                        }
                        button {
                            class: "button primary sm",
                            disabled: edit_busy() || active_pdf.read().is_none(),
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let Some(doc) = active_pdf.read().clone() else { return; };
                                    let api = api.clone();
                                    let pos = num_pos();
                                    let tpl = num_tpl();
                                    let start = num_start();
                                    let wm = watermark_txt();
                                    edit_busy.set(true);
                                    spawn(async move {
                                        match api.pdf_page_numbers(&doc.name, doc.bytes, &pos, &tpl, start, 10, &wm, "").await {
                                            Ok(res) if res.success => {
                                                let fname = res.filename.unwrap_or_else(|| "numbered.pdf".to_string());
                                                toast.success(format!("Stamped page numbers: {fname}"));
                                                on_complete.call(fname);
                                            }
                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Failed".to_string())),
                                            Err(e) => toast.error(e),
                                        }
                                        edit_busy.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Check, size: 14 }
                            span { "Apply Page Numbers" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn SignAnnotatePanel(
    on_complete: EventHandler<String>,
    #[props(default)] external_pdf: Option<(String, Vec<u8>)>,
    #[props(default)] external_pages: Option<usize>,
    #[props(default)] initial_mode: Option<&'static str>,
) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut target_pdf = use_signal(|| None::<NamedBytes>);
    let mut page_count = use_signal(|| external_pages.unwrap_or(1));
    let mut stamp_mode = use_signal(|| initial_mode.unwrap_or("signature")); // "signature", "image", "text"

    use_effect(use_reactive((&external_pdf, &external_pages), move |(ext_opt, pg_opt)| {
        if let Some((name, bytes)) = ext_opt {
            target_pdf.set(Some(NamedBytes { name, bytes }));
            if let Some(p) = pg_opt {
                page_count.set(p.max(1));
            }
        }
    }));

    use_effect(use_reactive(&initial_mode, move |mode_opt| {
        if let Some(m) = mode_opt {
            stamp_mode.set(m);
        }
    }));

    // Shared normalized placement on page (percentage 0-100 from top-left)
    let mut x_pct = use_signal(|| 62.0_f64);
    let mut y_pct = use_signal(|| 76.0_f64);
    let mut width_pct = use_signal(|| 26.0_f64);
    let mut page_spec = use_signal(|| "last".to_string());

    // Signature Pad state
    let mut sig_ink = use_signal(|| "#0f172a".to_string());
    let mut sig_caption = use_signal(String::new);

    // Image Stamp state
    let mut stamp_img = use_signal(|| None::<NamedBytes>);
    let mut remove_white = use_signal(|| true);

    // Text Annotation / Whiteout update state
    let mut anno_page = use_signal(|| 1usize);
    let mut anno_text = use_signal(String::new);
    let mut anno_size = use_signal(|| 13i32);
    let mut anno_color = use_signal(|| "#111827".to_string());
    let mut anno_whiteout = use_signal(|| false);

    let mut busy = use_signal(|| false);

    // Bind interactive HTML5 Canvas pointer drawing whenever signature tab mounts
    use_effect(move || {
        let mode = stamp_mode();
        if mode == "signature" {
            let ink = sig_ink();
            spawn(async move {
                let _ = document::eval(&format!(
                    r#"
                    window.__fastmojo_sig_color = '{ink}';
                    setTimeout(function() {{
                        let c = document.getElementById('fastmojo-sig-pad');
                        if (!c || c.__bound) return;
                        c.__bound = true;
                        let ctx = c.getContext('2d');
                        ctx.lineWidth = 2.6;
                        ctx.lineCap = 'round';
                        ctx.lineJoin = 'round';
                        let drawing = false;
                        function getPos(e) {{
                            let r = c.getBoundingClientRect();
                            let cx = e.touches ? e.touches[0].clientX : e.clientX;
                            let cy = e.touches ? e.touches[0].clientY : e.clientY;
                            return {{ x: (cx - r.left) * (c.width / r.width), y: (cy - r.top) * (c.height / r.height) }};
                        }}
                        c.addEventListener('pointerdown', function(e) {{
                            drawing = true;
                            let p = getPos(e);
                            ctx.strokeStyle = window.__fastmojo_sig_color || '#0f172a';
                            ctx.beginPath();
                            ctx.moveTo(p.x, p.y);
                        }});
                        c.addEventListener('pointermove', function(e) {{
                            if (!drawing) return;
                            ctx.strokeStyle = window.__fastmojo_sig_color || '#0f172a';
                            let p = getPos(e);
                            ctx.lineTo(p.x, p.y);
                            ctx.stroke();
                        }});
                        window.addEventListener('pointerup', function() {{ drawing = false; }});
                    }}, 40);
                    "#
                ));
            });
        }
    });

    rsx! {
        div { class: "pdf-tool-panel",
            div { class: "panel-header-row",
                div { class: "panel-title-with-count",
                    h2 { "Sign, Insert Image & Edit PDF Text" }
                    if let Some(ref p) = *target_pdf.read() {
                        span { class: "queue-count-badge", "{p.name} ({page_count()}p)" }
                    }
                }
                label { class: "button primary sm",
                    input {
                        class: "sr-only",
                        r#type: "file",
                        accept: ".pdf",
                        onchange: {
                            let api = api.clone();
                            move |e| {
                                let api = api.clone();
                                if let Some(f) = e.files().into_iter().next() {
                                    spawn(async move {
                                        if let Ok(b) = f.read_bytes().await {
                                            let bytes = b.to_vec();
                                            let fname = f.name();
                                            if let Ok(info) = api.pdf_inspect(&fname, bytes.clone()).await {
                                                if info.success && info.page_count > 0 {
                                                    page_count.set(info.page_count);
                                                }
                                            }
                                            target_pdf.set(Some(NamedBytes { name: fname, bytes }));
                                        }
                                    });
                                }
                            }
                        },
                    }
                    Icon { kind: IconKind::Upload, size: 14 }
                    span {
                        if target_pdf.read().is_some() { "Change PDF" } else { "Load Target PDF" }
                    }
                }
            }

            div { class: "segmented-control compact", style: "width: fit-content;",
                button {
                    class: if stamp_mode() == "signature" { "selected" } else { "" },
                    onclick: move |_| stamp_mode.set("signature"),
                    "Draw Signature"
                }
                button {
                    class: if stamp_mode() == "image" { "selected" } else { "" },
                    onclick: move |_| stamp_mode.set("image"),
                    "Insert Image / Logo"
                }
                button {
                    class: if stamp_mode() == "text" { "selected" } else { "" },
                    onclick: move |_| stamp_mode.set("text"),
                    "Add / Update Text"
                }
            }

            div { class: "pdf-sign-workbench",
                div { class: "pdf-sign-controls",
                    if stamp_mode() == "signature" {
                        div { class: "sig-pad-wrap",
                            div { class: "sig-pad-toolbar",
                                span { class: "label", "Draw Signature Below" }
                                div { class: "sig-ink-colors",
                                    for &(hex, cname) in &[("#0f172a", "Ink Black"), ("#1d4ed8", "Blue Pen"), ("#dc2626", "Red Seal")] {
                                        button {
                                            key: "{hex}",
                                            title: "{cname}",
                                            class: if sig_ink() == hex { "sig-color-btn active" } else { "sig-color-btn" },
                                            style: "background: {hex};",
                                            onclick: move |_| {
                                                sig_ink.set(hex.to_string());
                                                let h = hex;
                                                spawn(async move {
                                                    let _ = document::eval(&format!("window.__fastmojo_sig_color = '{h}';"));
                                                });
                                            },
                                        }
                                    }
                                    button {
                                        class: "btn-ghost sm",
                                        onclick: move |_| {
                                            spawn(async move {
                                                let _ = document::eval("let c = document.getElementById('fastmojo-sig-pad'); if (c) c.getContext('2d').clearRect(0, 0, c.width, c.height);");
                                            });
                                        },
                                        "Clear Pad"
                                    }
                                }
                            }
                            canvas {
                                id: "fastmojo-sig-pad",
                                class: "sig-canvas",
                                width: "480",
                                height: "150",
                            }
                        }
                        div { class: "pdf-field",
                            label { class: "label", "Optional Caption / Date Below Signature" }
                            input {
                                class: "input",
                                value: "{sig_caption}",
                                oninput: move |e| sig_caption.set(e.value()),
                                placeholder: "e.g. Digitally signed · 2026-11-28",
                            }
                        }
                    } else if stamp_mode() == "image" {
                        label { class: "file-drop", style: "padding: 16px;",
                            input {
                                class: "sr-only",
                                r#type: "file",
                                accept: "image/*,.png,.jpg,.jpeg,.webp",
                                onchange: move |e| {
                                    if let Some(f) = e.files().into_iter().next() {
                                        spawn(async move {
                                            if let Ok(b) = f.read_bytes().await {
                                                stamp_img.set(Some(NamedBytes { name: f.name(), bytes: b.to_vec() }));
                                            }
                                        });
                                    }
                                },
                            }
                            Icon { kind: IconKind::Image, size: 22 }
                            span {
                                if let Some(ref im) = *stamp_img.read() { "Loaded Image: {im.name}" } else { "Upload Logo, Photo, or Scanned Signature PNG" }
                            }
                        }
                        label { class: "pdf-toggle-check",
                            input {
                                r#type: "checkbox",
                                checked: remove_white(),
                                onchange: move |e| remove_white.set(e.checked()),
                            }
                            span { "Auto-make white background transparent" }
                        }
                    } else {
                        div { class: "pdf-inline-grid",
                            div { class: "pdf-field",
                                label { class: "label", "Target Page #" }
                                input {
                                    class: "input",
                                    r#type: "number",
                                    min: "1",
                                    max: "{page_count()}",
                                    value: "{anno_page}",
                                    oninput: move |e| {
                                        if let Ok(p) = e.value().parse::<usize>() { anno_page.set(p.max(1)); }
                                    },
                                }
                            }
                            div { class: "pdf-field",
                                label { class: "label", "Font Size (pt)" }
                                input {
                                    class: "input",
                                    r#type: "number",
                                    min: "8",
                                    max: "42",
                                    value: "{anno_size}",
                                    oninput: move |e| {
                                        if let Ok(s) = e.value().parse::<i32>() { anno_size.set(s.clamp(8, 42)); }
                                    },
                                }
                            }
                            div { class: "pdf-field",
                                label { class: "label", "Ink Color" }
                                select {
                                    class: "input",
                                    value: "{anno_color}",
                                    onchange: move |e| anno_color.set(e.value()),
                                    option { value: "#111827", "Dark Ink" }
                                    option { value: "#dc2626", "Signal Red" }
                                    option { value: "#2563eb", "Cobalt Blue" }
                                }
                            }
                        }
                        div { class: "pdf-field",
                            label { class: "label", "Text Content to Insert / Update" }
                            textarea {
                                class: "input",
                                rows: "3",
                                value: "{anno_text}",
                                oninput: move |e| anno_text.set(e.value()),
                                placeholder: "Enter text update, form field value, or note…",
                            }
                        }
                        label { class: "pdf-toggle-check",
                            input {
                                r#type: "checkbox",
                                checked: anno_whiteout(),
                                onchange: move |e| anno_whiteout.set(e.checked()),
                            }
                            span { "Cover existing background with whiteout box behind text" }
                        }
                    }

                    // Position Sliders
                    div { class: "pdf-pos-sliders",
                        if stamp_mode() != "text" {
                            div { class: "pdf-field",
                                label { class: "label", "Target Pages ('last', 'all', or '1,3')" }
                                input {
                                    class: "input",
                                    value: "{page_spec}",
                                    oninput: move |e| page_spec.set(e.value()),
                                }
                            }
                        }
                        div { class: "pdf-field",
                            label { class: "label", "X Position: {x_pct():.0}%" }
                            input {
                                class: "photo-zoom-slider",
                                style: "width: 100%;",
                                r#type: "range",
                                min: "2",
                                max: "90",
                                value: "{x_pct}",
                                oninput: move |e| {
                                    if let Ok(v) = e.value().parse::<f64>() { x_pct.set(v); }
                                },
                            }
                        }
                        div { class: "pdf-field",
                            label { class: "label", "Y Position: {y_pct():.0}%" }
                            input {
                                class: "photo-zoom-slider",
                                style: "width: 100%;",
                                r#type: "range",
                                min: "2",
                                max: "92",
                                value: "{y_pct}",
                                oninput: move |e| {
                                    if let Ok(v) = e.value().parse::<f64>() { y_pct.set(v); }
                                },
                            }
                        }
                        if stamp_mode() != "text" {
                            div { class: "pdf-field",
                                label { class: "label", "Stamp Width: {width_pct():.0}%" }
                                input {
                                    class: "photo-zoom-slider",
                                    style: "width: 100%;",
                                    r#type: "range",
                                    min: "8",
                                    max: "65",
                                    value: "{width_pct}",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<f64>() { width_pct.set(v); }
                                    },
                                }
                            }
                        }
                    }

                    div { class: "pdf-action-footer",
                        button {
                            class: "btn-primary",
                            disabled: busy() || target_pdf.read().is_none(),
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let Some(pdf_doc) = target_pdf.read().clone() else { return; };
                                    let api = api.clone();
                                    let mode = stamp_mode();
                                    let xp = x_pct();
                                    let yp = y_pct();
                                    let wp = width_pct();
                                    let ps = page_spec();

                                    if mode == "text" {
                                        let ap = anno_page();
                                        let at = anno_text();
                                        let asize = anno_size();
                                        let acol = anno_color();
                                        let awo = anno_whiteout();
                                        busy.set(true);
                                        spawn(async move {
                                            match api.pdf_annotate_text(&pdf_doc.name, pdf_doc.bytes, ap, &at, xp, yp, asize, &acol, awo, "").await {
                                                Ok(res) if res.success => {
                                                    let fname = res.filename.unwrap_or_else(|| "updated.pdf".to_string());
                                                    toast.success(format!("Updated PDF text: {fname}"));
                                                    on_complete.call(fname);
                                                }
                                                Ok(res) => toast.error(res.error.unwrap_or_else(|| "Annotation failed".to_string())),
                                                Err(e) => toast.error(e),
                                            }
                                            busy.set(false);
                                        });
                                    } else if mode == "image" {
                                        let Some(im) = stamp_img.read().clone() else {
                                            toast.error("Please select an image or logo to insert.");
                                            return;
                                        };
                                        let rm = remove_white();
                                        busy.set(true);
                                        spawn(async move {
                                            match api.pdf_stamp_image(&pdf_doc.name, pdf_doc.bytes, Some((im.name, im.bytes)), None, &ps, xp, yp, wp, "", rm, "").await {
                                                Ok(res) if res.success => {
                                                    let fname = res.filename.unwrap_or_else(|| "stamped.pdf".to_string());
                                                    toast.success(format!("Inserted image into PDF: {fname}"));
                                                    on_complete.call(fname);
                                                }
                                                Ok(res) => toast.error(res.error.unwrap_or_else(|| "Stamp failed".to_string())),
                                                Err(e) => toast.error(e),
                                            }
                                            busy.set(false);
                                        });
                                    } else {
                                        let cap = sig_caption();
                                        busy.set(true);
                                        spawn(async move {
                                            let mut ev = document::eval(
                                                "let c = document.getElementById('fastmojo-sig-pad');
                                                 if (!c) { dioxus.send(''); return; }
                                                 let ctx = c.getContext('2d');
                                                 let hasInk = ctx.getImageData(0, 0, c.width, c.height).data.some((v, i) => i % 4 === 3 && v > 0);
                                                 dioxus.send(hasInk ? c.toDataURL('image/png') : '');"
                                            );
                                            let sig_url = ev.recv::<String>().await.unwrap_or_default();
                                            if sig_url.is_empty() {
                                                toast.error("Please draw your signature on the pad first.");
                                                busy.set(false);
                                                return;
                                            }
                                            match api.pdf_stamp_image(&pdf_doc.name, pdf_doc.bytes, None, Some(sig_url), &ps, xp, yp, wp, &cap, false, "").await {
                                                Ok(res) if res.success => {
                                                    let fname = res.filename.unwrap_or_else(|| "signed.pdf".to_string());
                                                    toast.success(format!("Signature stamped onto PDF: {fname}"));
                                                    on_complete.call(fname);
                                                }
                                                Ok(res) => toast.error(res.error.unwrap_or_else(|| "Signing failed".to_string())),
                                                Err(e) => toast.error(e),
                                            }
                                            busy.set(false);
                                        });
                                    }
                                }
                            },
                            Icon { kind: IconKind::Save, size: 16 }
                            span {
                                if busy() { "Applying to PDF…" }
                                else if stamp_mode() == "text" { "Insert / Update Text on PDF" }
                                else if stamp_mode() == "image" { "Insert Image onto PDF" }
                                else { "Apply Signature to PDF" }
                            }
                        }
                    }
                }

                // Live Page Coordinate Visualizer
                div { class: "pdf-preview-col",
                    span { class: "label", "Page Placement Guide" }
                    div { class: "pdf-sheet-mockup",
                        div { class: "pdf-sheet-lines",
                            for idx in 0..7 {
                                div { key: "{idx}", class: "pdf-sheet-line" }
                            }
                        }
                        {
                            let marker_w = if stamp_mode() == "text" { 32.0 } else { width_pct() };
                            rsx! {
                                div {
                                    class: "pdf-placement-marker",
                                    style: "left: {x_pct}%; top: {y_pct}%; width: {marker_w}%;",
                                    if stamp_mode() == "text" { "Text" }
                                    else if stamp_mode() == "image" { "Image" }
                                    else { "Signature" }
                                }
                            }
                        }
                    }
                    span { class: "option-hint", "Use X / Y / Width sliders to position cleanly." }
                }
            }
        }
    }
}

#[component]
pub fn OcrPanel(
    on_complete: EventHandler<String>,
    #[props(default)] external_pdf: Option<(String, Vec<u8>)>,
) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let mut handoff = use_context::<HandoffState>();
    let nav = use_navigator();

    let mut source_file = use_signal(|| None::<NamedBytes>);
    let mut output_fmt = use_signal(|| "txt".to_string());
    let mut extracted_text = use_signal(String::new);
    let mut out_filename = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);

    use_effect(use_reactive(&external_pdf, move |ext_opt| {
        if let Some((name, bytes)) = ext_opt {
            source_file.set(Some(NamedBytes { name, bytes }));
        }
    }));

    rsx! {
        div { class: "pdf-tool-panel",
            div { class: "panel-header-row",
                div { class: "panel-title-with-count",
                    h2 { "Offline OCR (Image / Scanned PDF Text Extraction)" }
                    span { class: "badge badge-success", "Windows On-Device OCR" }
                }
            }

            label { class: "file-drop",
                input {
                    class: "sr-only",
                    r#type: "file",
                    accept: ".pdf,.png,.jpg,.jpeg,.webp,.bmp,.tiff",
                    onchange: move |e| {
                        if let Some(f) = e.files().into_iter().next() {
                            spawn(async move {
                                if let Ok(b) = f.read_bytes().await {
                                    source_file.set(Some(NamedBytes { name: f.name(), bytes: b.to_vec() }));
                                    extracted_text.set(String::new());
                                    out_filename.set(None);
                                }
                            });
                        }
                    },
                }
                span { class: "file-drop-icon",
                    Icon { kind: IconKind::Search, size: 28 }
                }
                strong {
                    if let Some(ref sf) = *source_file.read() {
                        "Loaded: {sf.name} ({sf.bytes.len() / 1024} KB)"
                    } else {
                        "Drop a scanned Image or PDF to extract searchable text locally"
                    }
                }
                span { class: "file-drop-subtext", "Supports PDF, PNG, JPG, WEBP, BMP, TIFF — zero cloud upload" }
            }

            div { class: "pdf-inline-row",
                div { class: "segmented-control compact",
                    for &(fmt, lbl) in &[("txt", "Plain Text (.TXT)"), ("docx", "Word (.DOCX)"), ("pdf", "Searchable PDF")] {
                        button {
                            key: "{fmt}",
                            class: if output_fmt() == fmt { "selected" } else { "" },
                            onclick: move |_| output_fmt.set(fmt.to_string()),
                            "{lbl}"
                        }
                    }
                }

                button {
                    class: "btn-primary",
                    disabled: busy() || source_file.read().is_none(),
                    onclick: {
                        let api = api.clone();
                        move |_| {
                            let Some(sf) = source_file.read().clone() else { return; };
                            let api = api.clone();
                            let fmt = output_fmt();
                            busy.set(true);
                            spawn(async move {
                                match api.pdf_ocr(&sf.name, sf.bytes, &fmt, "").await {
                                    Ok(res) if res.success => {
                                        let txt = res.text.unwrap_or_default();
                                        let fname = res.filename.unwrap_or_else(|| format!("ocr.{fmt}"));
                                        extracted_text.set(txt);
                                        out_filename.set(Some(fname.clone()));
                                        toast.success(format!("OCR extracted successfully: {fname}"));
                                        on_complete.call(fname);
                                    }
                                    Ok(res) => toast.error(res.error.unwrap_or_else(|| "OCR failed".to_string())),
                                    Err(e) => toast.error(e),
                                }
                                busy.set(false);
                            });
                        }
                    },
                    Icon { kind: IconKind::File, size: 16 }
                    span { if busy() { "Running Local OCR…" } else { "Run Offline OCR" } }
                }

                if let Some(ref fname) = *out_filename.read() {
                    a {
                        class: "dl-btn button sm",
                        href: "{api.convert_download_url(fname)}",
                        download: "{fname}",
                        Icon { kind: IconKind::Download, size: 14 }
                        span { "Download {fname}" }
                    }
                }
            }

            if !extracted_text.read().is_empty() {
                div { class: "pdf-field",
                    div { class: "panel-header-row", style: "margin-bottom: 6px;",
                        label { class: "label", "Extracted OCR Text" }
                        div { class: "pdf-inline-row",
                            button {
                                class: "button primary sm",
                                onclick: move |_| {
                                    let stem = source_file
                                        .read()
                                        .as_ref()
                                        .map(|sf| sf.name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&sf.name).to_string())
                                        .unwrap_or_else(|| "OCR_Extract".to_string());
                                    handoff.pending.set(PendingHandoff {
                                        vault_note_title: Some(format!("OCR_{stem}")),
                                        vault_note_body: Some(extracted_text.read().clone()),
                                        ..Default::default()
                                    });
                                    nav.push(Route::Vault {});
                                },
                                Icon { kind: IconKind::Vault, size: 14 }
                                span { "Save to Vault Note" }
                            }
                            button {
                                class: "button secondary sm",
                                onclick: move |_| {
                                    let t = extracted_text.read().clone();
                                    spawn(async move {
                                        let _ = document::eval(&format!("navigator.clipboard.writeText({t:?});"));
                                    });
                                    toast.success("Copied OCR text to clipboard");
                                },
                                "Copy Text"
                            }
                        }
                    }
                    textarea {
                        class: "input ocr-result-box",
                        rows: "8",
                        readonly: true,
                        value: "{extracted_text}",
                    }
                }
            }
        }
    }
}
