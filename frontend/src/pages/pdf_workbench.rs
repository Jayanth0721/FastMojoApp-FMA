//! PdfCraft-inspired 3-pane Document Workbench UI:
//! - Left "All Tools" & Page Outline Rail
//! - Center Stage: Visual Page Card Grid (with Undo/Redo, Rotate, Duplicate, Reorder),
//!   Live Native Reader, Visual Markup/Highlight/Redaction/Sticky-Notes, AES-256 Security & Metadata, and Split ZIP
//! - Right Document Inspector & Markup Thread Panel

use dioxus::prelude::*;

use crate::api::types::{PdfInspectResponse, PdfMarkupItem, PdfPageCardPlan};
use crate::api::use_api_client;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::pdf_tools::{OcrPanel, OrganizePageNumPanel, SignAnnotatePanel};

#[derive(Clone, Copy, PartialEq)]
enum WorkbenchView {
    Cards,
    SignText,
    Markup,
    Organize,
    Ocr,
    Reader,
    Security,
    SplitZip,
}

#[derive(Clone, PartialEq)]
struct WorkbenchCard {
    uid: usize,
    source_page: usize,
    width: f64,
    height: f64,
    rotate: i32,
    preview: String,
}

fn hydrate_from_inspect(
    info: PdfInspectResponse,
    mut cards: Signal<Vec<WorkbenchCard>>,
    mut initial_cards: Signal<Vec<WorkbenchCard>>,
    mut undo_stack: Signal<Vec<Vec<WorkbenchCard>>>,
    mut redo_stack: Signal<Vec<Vec<WorkbenchCard>>>,
    mut next_uid: Signal<usize>,
    mut selected_idx: Signal<usize>,
    mut meta_title: Signal<String>,
    mut meta_author: Signal<String>,
    mut meta_subject: Signal<String>,
) {
    let mut uid = next_uid();
    let built: Vec<WorkbenchCard> = info
        .pages
        .iter()
        .map(|p| {
            let c = WorkbenchCard {
                uid,
                source_page: p.page,
                width: p.width,
                height: p.height,
                rotate: 0,
                preview: p.preview.clone(),
            };
            uid += 1;
            c
        })
        .collect();
    next_uid.set(uid);
    cards.set(built.clone());
    initial_cards.set(built);
    undo_stack.set(Vec::new());
    redo_stack.set(Vec::new());
    selected_idx.set(0);
    meta_title.set(info.title);
    meta_author.set(info.author);
    meta_subject.set(info.subject);
}

fn push_undo(
    mut undo_stack: Signal<Vec<Vec<WorkbenchCard>>>,
    mut redo_stack: Signal<Vec<Vec<WorkbenchCard>>>,
    snapshot: Vec<WorkbenchCard>,
) {
    undo_stack.with_mut(|st| {
        if st.len() >= 30 {
            st.remove(0);
        }
        st.push(snapshot);
    });
    redo_stack.set(Vec::new());
}

#[component]
pub fn PdfWorkbenchPanel(on_complete: EventHandler<String>) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let mut view = use_signal(|| WorkbenchView::Cards);
    let mut pdf_name = use_signal(String::new);
    let mut pdf_bytes = use_signal(Vec::<u8>::new);
    let mut blob_url = use_signal(String::new);
    let mut inspect_info = use_signal(|| None::<PdfInspectResponse>);
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut out_file = use_signal(|| None::<String>);

    // Fearless In-Memory Card Editing with Undo / Redo Stacks
    let mut cards = use_signal(Vec::<WorkbenchCard>::new);
    let mut initial_cards = use_signal(Vec::<WorkbenchCard>::new);
    let mut undo_stack = use_signal(Vec::<Vec<WorkbenchCard>>::new);
    let mut redo_stack = use_signal(Vec::<Vec<WorkbenchCard>>::new);
    let mut next_uid = use_signal(|| 1usize);
    let mut selected_idx = use_signal(|| 0usize);

    // Markup / Highlight / Redaction / Sticky Comments State
    let mut markup_items = use_signal(Vec::<PdfMarkupItem>::new);
    let mut mk_kind = use_signal(|| "highlight".to_string());
    let mut mk_page = use_signal(|| 1usize);
    let mut mk_x = use_signal(|| 12.0_f64);
    let mut mk_y = use_signal(|| 20.0_f64);
    let mut mk_w = use_signal(|| 40.0_f64);
    let mut mk_h = use_signal(|| 6.0_f64);
    let mut mk_color = use_signal(|| "#facc15".to_string());
    let mut mk_text = use_signal(|| "Review note".to_string());

    // Security & Metadata State
    let mut meta_title = use_signal(String::new);
    let mut meta_author = use_signal(String::new);
    let mut meta_subject = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut remove_pwd = use_signal(|| false);
    let mut clean_rewrite = use_signal(|| true);

    // Split ZIP State
    let mut split_chunk = use_signal(|| 1usize);
    let mut output_name = use_signal(String::new);
    let mut sign_initial_mode = use_signal(|| "signature");

    let card_len = cards.read().len();
    let has_pdf = !pdf_bytes.read().is_empty();
    let active_ext_pdf = if has_pdf {
        Some((pdf_name(), pdf_bytes.read().clone()))
    } else {
        None
    };

    // Reload modified PDF back into Workbench when Sign/Edit/Organize saves a .pdf
    let sync_saved_output = {
        let api = api.clone();
        move |saved_filename: String| {
            out_file.set(Some(saved_filename.clone()));
            on_complete.call(saved_filename.clone());
            if !saved_filename.to_lowercase().ends_with(".pdf") {
                return;
            }
            let api = api.clone();
            let pwd = password();
            spawn(async move {
                if let Ok(raw) = api.download_converted_bytes(&saved_filename).await {
                    pdf_name.set(saved_filename.clone());
                    pdf_bytes.set(raw.clone());
                    let b64_len = raw.len();
                    if b64_len > 0 {
                        let byte_json = serde_json::to_string(&raw).unwrap_or_else(|_| "[]".to_string());
                        let mut ev = document::eval(&format!(
                            "const u8 = new Uint8Array({byte_json});
                             if (window.__pdfcraft_blob) URL.revokeObjectURL(window.__pdfcraft_blob);
                             window.__pdfcraft_blob = URL.createObjectURL(new Blob([u8], {{ type: 'application/pdf' }}));
                             dioxus.send(window.__pdfcraft_blob);"
                        ));
                        if let Ok(burl) = ev.recv::<String>().await {
                            blob_url.set(burl);
                        }
                    }
                    if let Ok(info) = api.pdf_inspect_with_password(&saved_filename, raw, &pwd).await {
                        inspect_info.set(Some(info.clone()));
                        hydrate_from_inspect(
                            info,
                            cards,
                            initial_cards,
                            undo_stack,
                            redo_stack,
                            next_uid,
                            selected_idx,
                            meta_title,
                            meta_author,
                            meta_subject,
                        );
                    }
                }
            });
        }
    };

    use_effect(move || {
        let cur_view = view();
        let loaded = !pdf_bytes.read().is_empty();
        if loaded && cur_view == WorkbenchView::Cards {
            spawn(async move {
                let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.staggerCards('.pdfcraft-cards-grid .pdfcraft-page-card');");
            });
        }
    });
    let is_locked = inspect_info
        .read()
        .as_ref()
        .map(|i| i.encrypted && i.page_count == 0)
        .unwrap_or(false);

    rsx! {
        div { class: "pdfcraft-workbench",
            // Top Unified Command Toolbar (Fearless Undo/Redo + Mode Views + Export)
            div { class: "pdfcraft-toolbar",
                div { class: "pdfcraft-toolbar-left",
                    label { class: "btn-primary sm", r#for: "pdfcraft-open-input",
                        Icon { kind: IconKind::Upload, size: 14 }
                        span { if has_pdf { "Open Another PDF" } else { "Open PDF" } }
                    }
                    input {
                        class: "sr-only",
                        id: "pdfcraft-open-input",
                        r#type: "file",
                        accept: ".pdf",
                        onchange: {
                            let api = api.clone();
                            move |e| {
                                if let Some(f) = e.files().into_iter().next() {
                                    let fname = f.name();
                                    let api = api.clone();
                                    out_file.set(None);
                                    markup_items.set(Vec::new());
                                    spawn(async move {
                                        if let Ok(b) = f.read_bytes().await {
                                            let raw = b.to_vec();
                                            pdf_name.set(fname.clone());
                                            pdf_bytes.set(raw.clone());
                                            output_name.set(format!(
                                                "{}_pdfcraft",
                                                fname.trim_end_matches(".pdf").trim_end_matches(".PDF")
                                            ));

                                            // Generate browser Blob URL for Live Reader iframe
                                            let mut ev = document::eval(
                                                r#"
                                                const el = document.getElementById("pdfcraft-open-input");
                                                if (el && el.files && el.files[0]) {
                                                    if (window.__pdfcraft_blob) URL.revokeObjectURL(window.__pdfcraft_blob);
                                                    window.__pdfcraft_blob = URL.createObjectURL(el.files[0]);
                                                    dioxus.send(window.__pdfcraft_blob);
                                                }
                                                "#,
                                            );
                                            if let Ok(burl) = ev.recv::<String>().await {
                                                blob_url.set(burl);
                                            }

                                            match api.pdf_inspect_with_password(&fname, raw, &password()).await {
                                                Ok(info) => {
                                                    let enc_locked = info.encrypted && info.page_count == 0;
                                                    inspect_info.set(Some(info.clone()));
                                                    hydrate_from_inspect(
                                                        info,
                                                        cards,
                                                        initial_cards,
                                                        undo_stack,
                                                        redo_stack,
                                                        next_uid,
                                                        selected_idx,
                                                        meta_title,
                                                        meta_author,
                                                        meta_subject,
                                                    );
                                                    if enc_locked {
                                                        toast.info("PDF is encrypted — enter password to unlock.");
                                                    } else {
                                                        toast.success(format!("Loaded {fname}"));
                                                    }
                                                }
                                                Err(err) => toast.error(err),
                                            }
                                        }
                                    });
                                }
                            }
                        },
                    }

                    if has_pdf {
                        span { class: "pdfcraft-doc-pill", title: "{pdf_name}", "{pdf_name}" }
                        span { class: "queue-count-badge", "{card_len} pages" }
                    }
                }

                div { class: "segmented-control compact pdfcraft-mode-tabs",
                    button {
                        class: if view() == WorkbenchView::Cards { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::Cards),
                        Icon { kind: IconKind::Grid, size: 14 }
                        span { "Cards" }
                    }
                    button {
                        class: if view() == WorkbenchView::SignText { "selected" } else { "" },
                        onclick: move |_| {
                            sign_initial_mode.set("signature");
                            view.set(WorkbenchView::SignText);
                        },
                        Icon { kind: IconKind::Edit, size: 14 }
                        span { "Sign & Text" }
                    }
                    button {
                        class: if view() == WorkbenchView::Markup { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::Markup),
                        Icon { kind: IconKind::Layers, size: 14 }
                        span { "Markup & Redact" }
                    }
                    button {
                        class: if view() == WorkbenchView::Organize { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::Organize),
                        Icon { kind: IconKind::Folder, size: 14 }
                        span { "Merge & Page #" }
                    }
                    button {
                        class: if view() == WorkbenchView::Ocr { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::Ocr),
                        Icon { kind: IconKind::Search, size: 14 }
                        span { "OCR" }
                    }
                    button {
                        class: if view() == WorkbenchView::Reader { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::Reader),
                        Icon { kind: IconKind::Eye, size: 14 }
                        span { "Reader" }
                    }
                    button {
                        class: if view() == WorkbenchView::Security { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::Security),
                        Icon { kind: IconKind::Lock, size: 14 }
                        span { "Security" }
                    }
                    button {
                        class: if view() == WorkbenchView::SplitZip { "selected" } else { "" },
                        onclick: move |_| view.set(WorkbenchView::SplitZip),
                        Icon { kind: IconKind::Archive, size: 14 }
                        span { "Split ZIP" }
                    }
                }

                div { class: "pdfcraft-toolbar-right",
                    if view() == WorkbenchView::Cards && has_pdf {
                        button {
                            class: "button secondary sm",
                            disabled: undo_stack.read().is_empty(),
                            title: "Undo last card edit",
                            onclick: move |_| {
                                let prev_opt = undo_stack.with_mut(|st| st.pop());
                                if let Some(prev) = prev_opt {
                                    let cur = cards.read().clone();
                                    redo_stack.with_mut(|r| r.push(cur));
                                    cards.set(prev);
                                }
                            },
                            "↶ Undo"
                        }
                        button {
                            class: "button secondary sm",
                            disabled: redo_stack.read().is_empty(),
                            title: "Redo card edit",
                            onclick: move |_| {
                                let next_opt = redo_stack.with_mut(|st| st.pop());
                                if let Some(nxt) = next_opt {
                                    let cur = cards.read().clone();
                                    undo_stack.with_mut(|u| u.push(cur));
                                    cards.set(nxt);
                                }
                            },
                            "↷ Redo"
                        }
                        button {
                            class: "button primary sm",
                            disabled: busy() || card_len == 0,
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let api = api.clone();
                                    let fname = pdf_name();
                                    let bytes = pdf_bytes.read().clone();
                                    let plan: Vec<PdfPageCardPlan> = cards
                                        .read()
                                        .iter()
                                        .map(|c| PdfPageCardPlan {
                                            source_page: c.source_page,
                                            rotate: c.rotate,
                                        })
                                        .collect();
                                    let pwd = password();
                                    let outn = output_name();
                                    busy.set(true);
                                    spawn(async move {
                                        match api.pdf_apply_cards(&fname, bytes, &plan, &pwd, &outn).await {
                                            Ok(res) if res.success => {
                                                let out = res.filename.unwrap_or_default();
                                                out_file.set(Some(out.clone()));
                                                on_complete.call(out.clone());
                                                toast.success(format!("Saved workbench PDF: {out}"));
                                            }
                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Save failed".to_string())),
                                            Err(e) => toast.error(e),
                                        }
                                        busy.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Save, size: 14 }
                            span { if busy() { "Saving…" } else { "Save PDF" } }
                        }
                    }

                    if let Some(ref fname) = *out_file.read() {
                        a {
                            class: "dl-btn button sm",
                            href: "{api.convert_download_url(fname)}",
                            download: "{fname}",
                            Icon { kind: IconKind::Download, size: 14 }
                            span { "Download" }
                        }
                    }
                }
            }

            if !has_pdf && view() == WorkbenchView::SignText {
                div { class: "tool-panel",
                    SignAnnotatePanel {
                        external_pdf: None,
                        initial_mode: Some(sign_initial_mode()),
                        on_complete: sync_saved_output.clone(),
                    }
                }
            } else if !has_pdf && view() == WorkbenchView::Organize {
                div { class: "tool-panel",
                    OrganizePageNumPanel {
                        external_pdf: None,
                        on_complete: sync_saved_output.clone(),
                    }
                }
            } else if !has_pdf && view() == WorkbenchView::Ocr {
                div { class: "tool-panel",
                    OcrPanel {
                        external_pdf: None,
                        on_complete: sync_saved_output.clone(),
                    }
                }
            } else if !has_pdf {
                label { class: "file-drop pdfcraft-empty-drop", r#for: "pdfcraft-open-input",
                    span { class: "file-drop-icon",
                        Icon { kind: IconKind::Layers, size: 36 }
                    }
                    strong { "Open a PDF in Unified PDF Workbench" }
                    span { class: "file-drop-subtext",
                        "Visual page cards, E-Signature Pad, Text Insert/Update, Merge, Page Numbers, Watermark, Markup & Redaction, Offline OCR, AES-256 Encryption, and Split ZIP — all in one workspace."
                    }
                }
            } else if is_locked {
                div { class: "pdf-subcard",
                    h3 { "Encrypted PDF Detected" }
                    p { class: "status-text", "Enter the document password to unlock pages, cards, and metadata." }
                    div { class: "pdf-inline-row",
                        input {
                            class: "input",
                            r#type: "password",
                            placeholder: "Current PDF password",
                            value: "{password}",
                            oninput: move |e| password.set(e.value()),
                        }
                        button {
                            class: "button primary sm",
                            onclick: {
                                let api = api.clone();
                                move |_| {
                                    let api = api.clone();
                                    let fname = pdf_name();
                                    let bytes = pdf_bytes.read().clone();
                                    let pwd = password();
                                    spawn(async move {
                                        match api.pdf_inspect_with_password(&fname, bytes, &pwd).await {
                                            Ok(info) => {
                                                let still_locked = info.encrypted && info.page_count == 0;
                                                inspect_info.set(Some(info.clone()));
                                                hydrate_from_inspect(
                                                    info,
                                                    cards,
                                                    initial_cards,
                                                    undo_stack,
                                                    redo_stack,
                                                    next_uid,
                                                    selected_idx,
                                                    meta_title,
                                                    meta_author,
                                                    meta_subject,
                                                );
                                                if still_locked {
                                                    toast.error("Incorrect password.");
                                                } else {
                                                    toast.success("PDF unlocked");
                                                }
                                            }
                                            Err(e) => toast.error(e),
                                        }
                                    });
                                }
                            },
                            "Unlock PDF"
                        }
                    }
                }
            } else {
                // 3-Pane PdfCraft Workbench Grid
                div { class: "pdfcraft-workspace",
                    // Left Rail: All Tools & Outline
                    aside { class: "pdfcraft-left-rail",
                        div { class: "pdfcraft-rail-title", "All Tools" }
                        div { class: "pdfcraft-tools-stack",
                            button {
                                class: "pdfcraft-rail-btn",
                                disabled: card_len == 0,
                                onclick: move |_| {
                                    let cur = cards.read().clone();
                                    let idx = selected_idx().min(cur.len().saturating_sub(1));
                                    if idx < cur.len() {
                                        push_undo(undo_stack, redo_stack, cur.clone());
                                        let mut nxt = cur;
                                        nxt[idx].rotate = (nxt[idx].rotate + 90) % 360;
                                        cards.set(nxt);
                                    }
                                },
                                Icon { kind: IconKind::Rotate, size: 14 }
                                span { "Rotate +90°" }
                            }
                            button {
                                class: "pdfcraft-rail-btn",
                                disabled: card_len == 0,
                                onclick: move |_| {
                                    let cur = cards.read().clone();
                                    let idx = selected_idx().min(cur.len().saturating_sub(1));
                                    if idx < cur.len() {
                                        push_undo(undo_stack, redo_stack, cur.clone());
                                        let mut nxt = cur;
                                        let uid = next_uid();
                                        next_uid.set(uid + 1);
                                        let mut dup = nxt[idx].clone();
                                        dup.uid = uid;
                                        nxt.insert(idx + 1, dup);
                                        cards.set(nxt);
                                        selected_idx.set(idx + 1);
                                    }
                                },
                                Icon { kind: IconKind::Plus, size: 14 }
                                span { "Duplicate Page" }
                            }
                            button {
                                class: "pdfcraft-rail-btn",
                                disabled: card_len < 2,
                                onclick: move |_| {
                                    let cur = cards.read().clone();
                                    push_undo(undo_stack, redo_stack, cur.clone());
                                    let mut nxt = cur;
                                    nxt.reverse();
                                    cards.set(nxt);
                                },
                                Icon { kind: IconKind::Convert, size: 14 }
                                span { "Reverse Order" }
                            }
                            button {
                                class: "pdfcraft-rail-btn",
                                disabled: undo_stack.read().is_empty(),
                                onclick: move |_| {
                                    let base = initial_cards.read().clone();
                                    let cur = cards.read().clone();
                                    push_undo(undo_stack, redo_stack, cur);
                                    cards.set(base);
                                    selected_idx.set(0);
                                },
                                Icon { kind: IconKind::Refresh, size: 14 }
                                span { "Reset Cards" }
                            }
                            button {
                                class: if view() == WorkbenchView::SignText && sign_initial_mode() == "signature" { "pdfcraft-rail-btn active" } else { "pdfcraft-rail-btn" },
                                onclick: move |_| {
                                    sign_initial_mode.set("signature");
                                    view.set(WorkbenchView::SignText);
                                },
                                Icon { kind: IconKind::Edit, size: 14 }
                                span { "Insert E-Signature" }
                            }
                            button {
                                class: if view() == WorkbenchView::SignText && sign_initial_mode() == "text" { "pdfcraft-rail-btn active" } else { "pdfcraft-rail-btn" },
                                onclick: move |_| {
                                    sign_initial_mode.set("text");
                                    view.set(WorkbenchView::SignText);
                                },
                                Icon { kind: IconKind::File, size: 14 }
                                span { "Add / Edit Text" }
                            }
                            button {
                                class: if view() == WorkbenchView::Organize { "pdfcraft-rail-btn active" } else { "pdfcraft-rail-btn" },
                                onclick: move |_| view.set(WorkbenchView::Organize),
                                Icon { kind: IconKind::Layers, size: 14 }
                                span { "Merge & Page #" }
                            }
                            button {
                                class: if view() == WorkbenchView::Ocr { "pdfcraft-rail-btn active" } else { "pdfcraft-rail-btn" },
                                onclick: move |_| view.set(WorkbenchView::Ocr),
                                Icon { kind: IconKind::Search, size: 14 }
                                span { "Offline OCR" }
                            }
                        }

                        div { class: "pdfcraft-rail-title", style: "margin-top: 8px;", "Page Outline" }
                        div { class: "pdfcraft-outline-list",
                            for (i, c) in cards.read().clone().into_iter().enumerate() {
                                {
                                    let is_sel = selected_idx() == i;
                                    let src_pg = c.source_page;
                                    rsx! {
                                        button {
                                            key: "out-{c.uid}",
                                            class: if is_sel { "pdfcraft-outline-item active" } else { "pdfcraft-outline-item" },
                                            onclick: move |_| {
                                                selected_idx.set(i);
                                                mk_page.set(src_pg);
                                            },
                                            span { "P{i + 1} (src #{c.source_page})" }
                                            if c.rotate != 0 {
                                                span { class: "pdfcraft-rot-chip", "{c.rotate}°" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Center Stage
                    div { class: "pdfcraft-center-stage",
                        if view() == WorkbenchView::Cards {
                            div { class: "pdfcraft-cards-grid",
                                for (i, card) in cards.read().clone().into_iter().enumerate() {
                                    {
                                        let is_sel = selected_idx() == i;
                                        let rot = card.rotate;
                                        let snippet = if card.preview.is_empty() {
                                            "Scanned / graphical page".to_string()
                                        } else {
                                            card.preview.clone()
                                        };
                                        rsx! {
                                            div {
                                                key: "card-{card.uid}",
                                                class: if is_sel { "pdfcraft-page-card selected" } else { "pdfcraft-page-card" },
                                                onclick: move |_| selected_idx.set(i),
                                                div { class: "pdfcraft-card-head",
                                                    span { class: "pdfcraft-page-num", "Page {i + 1}" }
                                                    span { class: "pdf-row-meta", "src #{card.source_page} · {card.width as i32}×{card.height as i32}" }
                                                }
                                                div { class: "pdfcraft-card-sheet",
                                                    div {
                                                        class: "pdfcraft-sheet-preview",
                                                        style: "transform: rotate({rot}deg);",
                                                        p { "{snippet}" }
                                                    }
                                                    if rot != 0 {
                                                        span { class: "pdfcraft-card-rot-badge", "{rot}°" }
                                                    }
                                                }
                                                div { class: "pdfcraft-card-actions",
                                                    button {
                                                        class: "icon-button xs",
                                                        disabled: i == 0,
                                                        title: "Move earlier",
                                                        onclick: move |e| {
                                                            e.stop_propagation();
                                                            let cur = cards.read().clone();
                                                            if i > 0 {
                                                                push_undo(undo_stack, redo_stack, cur.clone());
                                                                let mut nxt = cur;
                                                                nxt.swap(i, i - 1);
                                                                cards.set(nxt);
                                                                selected_idx.set(i - 1);
                                                            }
                                                        },
                                                        Icon { kind: IconKind::ChevronLeft, size: 12 }
                                                    }
                                                    button {
                                                        class: "icon-button xs",
                                                        disabled: i + 1 >= card_len,
                                                        title: "Move later",
                                                        onclick: move |e| {
                                                            e.stop_propagation();
                                                            let cur = cards.read().clone();
                                                            if i + 1 < cur.len() {
                                                                push_undo(undo_stack, redo_stack, cur.clone());
                                                                let mut nxt = cur;
                                                                nxt.swap(i, i + 1);
                                                                cards.set(nxt);
                                                                selected_idx.set(i + 1);
                                                            }
                                                        },
                                                        Icon { kind: IconKind::ChevronRight, size: 12 }
                                                    }
                                                    button {
                                                        class: "icon-button xs",
                                                        title: "Rotate +90°",
                                                        onclick: move |e| {
                                                            e.stop_propagation();
                                                            let cur = cards.read().clone();
                                                            push_undo(undo_stack, redo_stack, cur.clone());
                                                            let mut nxt = cur;
                                                            nxt[i].rotate = (nxt[i].rotate + 90) % 360;
                                                            cards.set(nxt);
                                                        },
                                                        Icon { kind: IconKind::Rotate, size: 12 }
                                                    }
                                                    button {
                                                        class: "icon-button xs",
                                                        title: "Duplicate page",
                                                        onclick: move |e| {
                                                            e.stop_propagation();
                                                            let cur = cards.read().clone();
                                                            push_undo(undo_stack, redo_stack, cur.clone());
                                                            let mut nxt = cur;
                                                            let uid = next_uid();
                                                            next_uid.set(uid + 1);
                                                            let mut dup = nxt[i].clone();
                                                            dup.uid = uid;
                                                            nxt.insert(i + 1, dup);
                                                            cards.set(nxt);
                                                        },
                                                        Icon { kind: IconKind::Plus, size: 12 }
                                                    }
                                                    button {
                                                        class: "icon-button xs danger",
                                                        disabled: card_len <= 1,
                                                        title: "Remove page",
                                                        onclick: move |e| {
                                                            e.stop_propagation();
                                                            let cur = cards.read().clone();
                                                            if cur.len() > 1 {
                                                                push_undo(undo_stack, redo_stack, cur.clone());
                                                                let mut nxt = cur;
                                                                nxt.remove(i);
                                                                cards.set(nxt);
                                                                selected_idx.set(i.min(card_len.saturating_sub(2)));
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Trash, size: 12 }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::SignText {
                            SignAnnotatePanel {
                                external_pdf: active_ext_pdf.clone(),
                                external_pages: Some(card_len.max(1)),
                                initial_mode: Some(sign_initial_mode()),
                                on_complete: sync_saved_output.clone(),
                            }
                        } else if view() == WorkbenchView::Organize {
                            OrganizePageNumPanel {
                                external_pdf: active_ext_pdf.clone(),
                                external_pages: Some(card_len.max(1)),
                                on_complete: sync_saved_output.clone(),
                            }
                        } else if view() == WorkbenchView::Ocr {
                            OcrPanel {
                                external_pdf: active_ext_pdf.clone(),
                                on_complete: sync_saved_output.clone(),
                            }
                        } else if view() == WorkbenchView::Reader {
                            if !blob_url.read().is_empty() {
                                iframe {
                                    class: "pdfcraft-reader-frame",
                                    src: "{blob_url}",
                                    title: "Live PDF Reader",
                                }
                            } else {
                                p { class: "status-text", "Loading PDF reader…" }
                            }
                        } else if view() == WorkbenchView::Markup {
                            div { class: "pdf-sign-workbench",
                                div { class: "pdf-sign-controls",
                                    h3 { "Highlights, Redaction Blackout, Sticky Notes & Stamps" }
                                    div { class: "segmented-control compact",
                                        for &(k, lbl) in &[("highlight", "Highlight"), ("redact", "Redact"), ("comment", "Sticky Note"), ("stamp", "Stamp Badge")] {
                                            button {
                                                key: "{k}",
                                                class: if mk_kind() == k { "selected" } else { "" },
                                                onclick: move |_| {
                                                    mk_kind.set(k.to_string());
                                                    if k == "redact" {
                                                        mk_color.set("#000000".to_string());
                                                    } else if k == "stamp" {
                                                        mk_color.set("#dc2626".to_string());
                                                        mk_text.set("CONFIDENTIAL".to_string());
                                                    } else if k == "comment" {
                                                        mk_color.set("#fef3c7".to_string());
                                                    } else {
                                                        mk_color.set("#facc15".to_string());
                                                    }
                                                },
                                                "{lbl}"
                                            }
                                        }
                                    }

                                    div { class: "pdf-inline-grid",
                                        div { class: "pdf-field",
                                            label { class: "label", "Page #" }
                                            input {
                                                class: "input",
                                                r#type: "number",
                                                min: "1",
                                                max: "{card_len.max(1)}",
                                                value: "{mk_page}",
                                                oninput: move |e| {
                                                    if let Ok(v) = e.value().parse::<usize>() {
                                                        mk_page.set(v.clamp(1, card_len.max(1)));
                                                    }
                                                },
                                            }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Color" }
                                            div { class: "sig-ink-colors",
                                                for &(hex, cname) in &[("#facc15", "Yellow"), ("#4ade80", "Mint"), ("#60a5fa", "Blue"), ("#dc2626", "Red"), ("#000000", "Black")] {
                                                    button {
                                                        key: "{hex}",
                                                        class: if mk_color() == hex { "sig-color-btn active" } else { "sig-color-btn" },
                                                        style: "background: {hex};",
                                                        title: "{cname}",
                                                        onclick: move |_| mk_color.set(hex.to_string()),
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    if mk_kind() == "comment" || mk_kind() == "stamp" {
                                        div { class: "pdf-field",
                                            label { class: "label", if mk_kind() == "stamp" { "Stamp Label" } else { "Sticky Comment Text" } }
                                            input {
                                                class: "input",
                                                value: "{mk_text}",
                                                oninput: move |e| mk_text.set(e.value()),
                                            }
                                        }
                                    }

                                    div { class: "pdf-pos-sliders",
                                        div { class: "pdf-field",
                                            label { class: "label", "X: {mk_x():.0}%" }
                                            input { r#type: "range", min: "2", max: "85", value: "{mk_x() as i32}", oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { mk_x.set(v); } }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Y: {mk_y():.0}%" }
                                            input { r#type: "range", min: "2", max: "88", value: "{mk_y() as i32}", oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { mk_y.set(v); } }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Width: {mk_w():.0}%" }
                                            input { r#type: "range", min: "8", max: "90", value: "{mk_w() as i32}", oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { mk_w.set(v); } }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Height: {mk_h():.0}%" }
                                            input { r#type: "range", min: "3", max: "40", value: "{mk_h() as i32}", oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { mk_h.set(v); } }
                                        }
                                    }

                                    div { class: "pdf-inline-row",
                                        button {
                                            class: "button secondary sm",
                                            onclick: move |_| {
                                                markup_items.with_mut(|list| {
                                                    list.push(PdfMarkupItem {
                                                        kind: mk_kind(),
                                                        page: mk_page(),
                                                        x_pct: mk_x(),
                                                        y_pct: mk_y(),
                                                        w_pct: mk_w(),
                                                        h_pct: mk_h(),
                                                        text: mk_text(),
                                                        color: mk_color(),
                                                    });
                                                });
                                                toast.success("Added markup layer");
                                            },
                                            Icon { kind: IconKind::Plus, size: 14 }
                                            span { "Add Markup Layer" }
                                        }
                                        button {
                                            class: "button primary sm",
                                            disabled: busy() || markup_items.read().is_empty(),
                                            onclick: {
                                                let api = api.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let fname = pdf_name();
                                                    let bytes = pdf_bytes.read().clone();
                                                    let items = markup_items.read().clone();
                                                    let pwd = password();
                                                    let outn = output_name();
                                                    busy.set(true);
                                                    spawn(async move {
                                                        match api.pdf_markup(&fname, bytes, &items, &pwd, &outn).await {
                                                            Ok(res) if res.success => {
                                                                let out = res.filename.unwrap_or_default();
                                                                out_file.set(Some(out.clone()));
                                                                on_complete.call(out.clone());
                                                                toast.success(format!("Exported marked PDF: {out}"));
                                                            }
                                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Markup failed".to_string())),
                                                            Err(e) => toast.error(e),
                                                        }
                                                        busy.set(false);
                                                    });
                                                }
                                            },
                                            Icon { kind: IconKind::Save, size: 14 }
                                            span { if busy() { "Rendering…" } else { "Apply & Export PDF" } }
                                        }
                                    }
                                }

                                div { class: "pdf-preview-col",
                                    label { class: "label", "Page {mk_page} Markup Preview" }
                                    div { class: "pdf-sheet-mockup",
                                        div { class: "pdf-sheet-lines",
                                            for idx in 0..10 {
                                                div { key: "{idx}", class: "pdf-sheet-line" }
                                            }
                                        }
                                        div {
                                            class: "pdf-placement-marker",
                                            style: "left: {mk_x()}%; top: {mk_y()}%; width: {mk_w()}%; height: {mk_h()}%; background: {mk_color()}; opacity: 0.55; color: #111827;",
                                            "{mk_kind().to_uppercase()}"
                                        }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Security {
                            div { class: "pdf-subcard",
                                h3 { "Document Metadata & AES-256 Encryption" }
                                div { class: "pdf-inline-grid",
                                    div { class: "pdf-field",
                                        label { class: "label", "Document Title" }
                                        input { class: "input", value: "{meta_title}", oninput: move |e| meta_title.set(e.value()) }
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Author" }
                                        input { class: "input", value: "{meta_author}", oninput: move |e| meta_author.set(e.value()) }
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Subject" }
                                        input { class: "input", value: "{meta_subject}", oninput: move |e| meta_subject.set(e.value()) }
                                    }
                                }
                                div { class: "pdf-inline-grid",
                                    div { class: "pdf-field",
                                        label { class: "label", "Set Password (AES-256 Encryption)" }
                                        input {
                                            class: "input",
                                            r#type: "password",
                                            placeholder: "Leave blank to keep unlocked",
                                            value: "{new_password}",
                                            oninput: move |e| new_password.set(e.value()),
                                        }
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Output Filename" }
                                        input { class: "input", value: "{output_name}", oninput: move |e| output_name.set(e.value()) }
                                    }
                                }
                                div { class: "pdf-inline-row",
                                    label { class: "pdf-toggle-check",
                                        input { r#type: "checkbox", checked: remove_pwd(), onchange: move |e| remove_pwd.set(e.checked()) }
                                        span { "Remove existing password" }
                                    }
                                    label { class: "pdf-toggle-check",
                                        input { r#type: "checkbox", checked: clean_rewrite(), onchange: move |e| clean_rewrite.set(e.checked()) }
                                        span { "Clean structural rewrite (deduplicate objects)" }
                                    }
                                }
                                button {
                                    class: "button primary sm",
                                    disabled: busy(),
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            let api = api.clone();
                                            let fname = pdf_name();
                                            let bytes = pdf_bytes.read().clone();
                                            let t = meta_title();
                                            let a = meta_author();
                                            let s = meta_subject();
                                            let cp = password();
                                            let np = new_password();
                                            let rp = remove_pwd();
                                            let cr = clean_rewrite();
                                            let outn = output_name();
                                            busy.set(true);
                                            spawn(async move {
                                                match api.pdf_security_meta(&fname, bytes, &t, &a, &s, &cp, &np, rp, cr, &outn).await {
                                                    Ok(res) if res.success => {
                                                        let out = res.filename.unwrap_or_default();
                                                        out_file.set(Some(out.clone()));
                                                        on_complete.call(out.clone());
                                                        toast.success(format!("Saved security & metadata PDF: {out}"));
                                                    }
                                                    Ok(res) => toast.error(res.error.unwrap_or_else(|| "Failed".to_string())),
                                                    Err(e) => toast.error(e),
                                                }
                                                busy.set(false);
                                            });
                                        }
                                    },
                                    Icon { kind: IconKind::Lock, size: 14 }
                                    span { if busy() { "Saving…" } else { "Save Security & Metadata" } }
                                }
                            }
                        } else {
                            div { class: "pdf-subcard",
                                h3 { "Split PDF Into Separate Files (ZIP Package)" }
                                div { class: "pdf-inline-grid",
                                    div { class: "pdf-field",
                                        label { class: "label", "Pages per PDF File" }
                                        input {
                                            class: "input",
                                            r#type: "number",
                                            min: "1",
                                            max: "{card_len.max(1)}",
                                            value: "{split_chunk}",
                                            oninput: move |e| {
                                                if let Ok(v) = e.value().parse::<usize>() {
                                                    split_chunk.set(v.max(1));
                                                }
                                            },
                                        }
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Output ZIP Name" }
                                        input { class: "input", value: "{output_name}", oninput: move |e| output_name.set(e.value()) }
                                    }
                                }
                                button {
                                    class: "button primary sm",
                                    disabled: busy(),
                                    onclick: {
                                        let api = api.clone();
                                        move |_| {
                                            let api = api.clone();
                                            let fname = pdf_name();
                                            let bytes = pdf_bytes.read().clone();
                                            let cs = split_chunk();
                                            let pwd = password();
                                            let outn = output_name();
                                            busy.set(true);
                                            spawn(async move {
                                                match api.pdf_split_zip(&fname, bytes, cs, &pwd, &outn).await {
                                                    Ok(res) if res.success => {
                                                        let out = res.filename.unwrap_or_default();
                                                        out_file.set(Some(out.clone()));
                                                        on_complete.call(out.clone());
                                                        toast.success(format!("Split into ZIP: {out}"));
                                                    }
                                                    Ok(res) => toast.error(res.error.unwrap_or_else(|| "Split failed".to_string())),
                                                    Err(e) => toast.error(e),
                                                }
                                                busy.set(false);
                                            });
                                        }
                                    },
                                    Icon { kind: IconKind::Archive, size: 14 }
                                    span { if busy() { "Splitting…" } else { "Split & Export ZIP" } }
                                }
                            }
                        }
                    }

                    // Right Rail: Document Inspector & Queued Comments/Markup Thread
                    aside { class: "pdfcraft-right-rail",
                        div { class: "pdfcraft-rail-title", "Inspector" }
                        if let Some(ref info) = *inspect_info.read() {
                            div { class: "pdfcraft-inspector-box",
                                div { class: "pdfcraft-meta-kv",
                                    span { "Pages" }
                                    strong { "{card_len} (orig {info.page_count})" }
                                }
                                div { class: "pdfcraft-meta-kv",
                                    span { "Security" }
                                    strong { if info.encrypted { "Encrypted" } else { "Unlocked" } }
                                }
                                if !meta_title.read().trim().is_empty() {
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Title" }
                                        strong { "{meta_title}" }
                                    }
                                }
                                if !meta_author.read().trim().is_empty() {
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Author" }
                                        strong { "{meta_author}" }
                                    }
                                }
                            }
                        }

                        div { class: "pdfcraft-rail-title", style: "margin-top: 10px;",
                            "Markup Layers ({markup_items.read().len()})"
                        }
                        if markup_items.read().is_empty() {
                            p { class: "status-text", "No highlights, redactions, or comments queued yet." }
                        } else {
                            div { class: "pdfcraft-outline-list",
                                for (idx, item) in markup_items.read().clone().into_iter().enumerate() {
                                    div { key: "mk-{idx}", class: "pdfcraft-markup-row",
                                        div { class: "pdfcraft-markup-meta",
                                            span { class: "format-chip", "P{item.page} · {item.kind}" }
                                            if !item.text.is_empty() {
                                                span { class: "pdfcraft-markup-txt", "{item.text}" }
                                            }
                                        }
                                        button {
                                            class: "icon-button xs danger",
                                            onclick: move |_| {
                                                markup_items.with_mut(|l| {
                                                    if idx < l.len() { l.remove(idx); }
                                                });
                                            },
                                            Icon { kind: IconKind::Trash, size: 12 }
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
}
