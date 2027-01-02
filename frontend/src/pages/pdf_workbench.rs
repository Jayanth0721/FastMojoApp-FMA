//! Acrobat Studio & PdfCraft-Inspired Document Workbench UI:
//! - Top Mode Strip (`All tools | Read | Edit | Convert | E-Sign`) + Find text/tools + Save/Compress
//! - Left Collapsible Scrollable "All tools" Drawer with color-coded icons
//! - Floating Canvas Tool HUD Pill (Select, Comment, Highlight, Text, Redact, Stamp, E-Sign, Measure 2D)
//! - Center Darkroom Document Canvas powered by PyMuPDF high-DPI rendering + Organizable Thumbnail Cards
//! - Right Vertical Navigation Strip (Thumbnails, Bookmarks/ToC, Markup Layers, Measurements+CSV, Inspector)
//!   plus live Page Stepper (`1 / N`), Rotate, Fit Width, and Zoom controls.

use std::collections::HashMap;

use dioxus::prelude::*;

use crate::api::types::{
    PdfCompareResponse, PdfFormWidget, PdfInspectResponse, PdfMarkupItem, PdfNewFormField,
    PdfPageCardPlan, PdfSearchMatch, PdfSignatureInfo, PdfStandardsResponse,
};
use crate::api::use_api_client;
use crate::components::blueprint::{BlueprintGraphic, BlueprintKind};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::pdf_tools::{OcrPanel, OrganizePageNumPanel, SignAnnotatePanel};

/// Scale a logical PDF zoom by the device pixel ratio so rendered page images
/// stay crisp on HiDPI displays (the CSS sheet still sizes by the logical zoom).
fn pdf_render_zoom(logical_zoom: f64) -> f64 {
    #[cfg(target_arch = "wasm32")]
    let dpr = web_sys::window()
        .map(|w| w.device_pixel_ratio())
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(1.0)
        .clamp(1.0, 2.0);
    #[cfg(not(target_arch = "wasm32"))]
    let dpr = 1.0_f64;
    (logical_zoom * dpr).clamp(0.5, 3.0)
}

#[derive(Clone, Copy, PartialEq)]
enum TopMode {
    AllTools,
    Read,
    Edit,
    Convert,
    ESign,
}

#[derive(Clone, Copy, PartialEq)]
enum WorkbenchView {
    Canvas,
    Cards,
    SignText,
    Organize,
    Ocr,
    Reader,
    Security,
    Compress,
    Compare,
    Forms,
    Certificates,
    Standards,
    Guided,
    SplitZip,
}

#[derive(Clone, Copy, PartialEq)]
enum CanvasTool {
    Select,
    Comment,
    Highlight,
    Text,
    Redact,
    Stamp,
    Measure,
}

impl CanvasTool {
    fn label(&self) -> &'static str {
        match self {
            CanvasTool::Select => "Select / Pan",
            CanvasTool::Comment => "Sticky Note",
            CanvasTool::Highlight => "Highlight",
            CanvasTool::Text => "Add Text",
            CanvasTool::Redact => "Redact (Permanent)",
            CanvasTool::Stamp => "Stamp Badge",
            CanvasTool::Measure => "Measure 2D",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RightPanel {
    Thumbnails,
    Bookmarks,
    Layers,
    Measurements,
    Inspector,
}

#[derive(Clone, Copy, PartialEq)]
enum ReadLayout {
    Single,
    TwoUp,
    Continuous,
}

impl ReadLayout {
    fn short_label(&self) -> &'static str {
        match self {
            ReadLayout::Single => "1P",
            ReadLayout::TwoUp => "2P",
            ReadLayout::Continuous => "All",
        }
    }
    fn next(&self) -> ReadLayout {
        match self {
            ReadLayout::Single => ReadLayout::TwoUp,
            ReadLayout::TwoUp => ReadLayout::Continuous,
            ReadLayout::Continuous => ReadLayout::Single,
        }
    }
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

#[derive(Clone, PartialEq)]
struct MeasureEntry {
    page: usize,
    x1_pct: f64,
    y1_pct: f64,
    x2_pct: f64,
    y2_pct: f64,
    dist_pt: f64,
    dist_mm: f64,
    dist_in: f64,
}

struct PaletteToolDef {
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    color_cls: &'static str,
    icon: IconKind,
}

const ALL_PALETTE_TOOLS: &[PaletteToolDef] = &[
    PaletteToolDef {
        id: "edit_pdf",
        label: "Edit a PDF",
        hint: "Canvas text & overlays",
        color_cls: "tool-ico-rose",
        icon: IconKind::Edit,
    },
    PaletteToolDef {
        id: "export_pdf",
        label: "Organize pages",
        hint: "Cards, rotate, delete",
        color_cls: "tool-ico-emerald",
        icon: IconKind::Grid,
    },
    PaletteToolDef {
        id: "combine",
        label: "Combine files",
        hint: "Merge PDFs & page #",
        color_cls: "tool-ico-violet",
        icon: IconKind::Layers,
    },
    PaletteToolDef {
        id: "esign",
        label: "Request e-signatures",
        hint: "Draw & stamp signature",
        color_cls: "tool-ico-rose",
        icon: IconKind::Check,
    },
    PaletteToolDef {
        id: "ocr",
        label: "Scan & OCR",
        hint: "Offline text extraction",
        color_cls: "tool-ico-emerald",
        icon: IconKind::Search,
    },
    PaletteToolDef {
        id: "protect",
        label: "Protect a PDF",
        hint: "AES-256 lock & metadata",
        color_cls: "tool-ico-blue",
        icon: IconKind::Lock,
    },
    PaletteToolDef {
        id: "redact",
        label: "Redact a PDF",
        hint: "Permanent glyph erase",
        color_cls: "tool-ico-rose",
        icon: IconKind::Trash,
    },
    PaletteToolDef {
        id: "compress",
        label: "Compress a PDF",
        hint: "Deflate & clean objects",
        color_cls: "tool-ico-amber",
        icon: IconKind::Archive,
    },
    PaletteToolDef {
        id: "comments",
        label: "Add comments",
        hint: "Click page to pin note",
        color_cls: "tool-ico-amber",
        icon: IconKind::File,
    },
    PaletteToolDef {
        id: "highlight",
        label: "Highlight text",
        hint: "Click page to highlight",
        color_cls: "tool-ico-cyan",
        icon: IconKind::Sliders,
    },
    PaletteToolDef {
        id: "stamp",
        label: "Add a stamp",
        hint: "APPROVED / CONFIDENTIAL",
        color_cls: "tool-ico-violet",
        icon: IconKind::Grip,
    },
    PaletteToolDef {
        id: "measure",
        label: "Measure objects",
        hint: "2D pt / mm / in + CSV",
        color_cls: "tool-ico-violet",
        icon: IconKind::AspectRatio,
    },
    PaletteToolDef {
        id: "forms",
        label: "Prepare a form",
        hint: "Fill & author AcroForms",
        color_cls: "tool-ico-blue",
        icon: IconKind::Check,
    },
    PaletteToolDef {
        id: "compare",
        label: "Compare files",
        hint: "Side-by-side & text diff",
        color_cls: "tool-ico-rose",
        icon: IconKind::Convert,
    },
    PaletteToolDef {
        id: "certificate",
        label: "Use a certificate",
        hint: "PKCS#12 X.509 signing",
        color_cls: "tool-ico-cyan",
        icon: IconKind::Lock,
    },
    PaletteToolDef {
        id: "standards",
        label: "Apply PDF standards",
        hint: "PDF/A audit & sanitize",
        color_cls: "tool-ico-emerald",
        icon: IconKind::Check,
    },
    PaletteToolDef {
        id: "guided",
        label: "Use guided actions",
        hint: "One-click multi-step",
        color_cls: "tool-ico-violet",
        icon: IconKind::Sliders,
    },
    PaletteToolDef {
        id: "split",
        label: "Split & Export ZIP",
        hint: "Chunk pages into files",
        color_cls: "tool-ico-blue",
        icon: IconKind::Split,
    },
    PaletteToolDef {
        id: "reader",
        label: "Native Browser Reader",
        hint: "Full embedded viewer",
        color_cls: "tool-ico-cyan",
        icon: IconKind::Eye,
    },
];

#[derive(Clone, PartialEq)]
struct CardHistoryEntry {
    label: String,
    cards: Vec<WorkbenchCard>,
}

fn hydrate_from_inspect(
    info: PdfInspectResponse,
    mut cards: Signal<Vec<WorkbenchCard>>,
    mut initial_cards: Signal<Vec<WorkbenchCard>>,
    mut undo_stack: Signal<Vec<CardHistoryEntry>>,
    mut redo_stack: Signal<Vec<CardHistoryEntry>>,
    mut next_uid: Signal<usize>,
    mut selected_idx: Signal<usize>,
    mut current_page: Signal<usize>,
    mut meta_title: Signal<String>,
    mut meta_author: Signal<String>,
    mut meta_subject: Signal<String>,
    preserve_history: bool,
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
                rotate: p.rotation,
                preview: p.preview.clone(),
            };
            uid += 1;
            c
        })
        .collect();
    let max_pg = built.len().max(1);
    next_uid.set(uid);
    cards.set(built.clone());
    initial_cards.set(built);
    if !preserve_history {
        undo_stack.set(Vec::new());
        redo_stack.set(Vec::new());
    }
    selected_idx.set(0);
    current_page.set(current_page().clamp(1, max_pg));
    meta_title.set(info.title);
    meta_author.set(info.author);
    meta_subject.set(info.subject);
}

fn push_undo(
    mut undo_stack: Signal<Vec<CardHistoryEntry>>,
    mut redo_stack: Signal<Vec<CardHistoryEntry>>,
    label: impl Into<String>,
    snapshot: Vec<WorkbenchCard>,
) {
    let entry = CardHistoryEntry {
        label: label.into(),
        cards: snapshot,
    };
    undo_stack.with_mut(|st| {
        if st.len() >= 30 {
            st.remove(0);
        }
        st.push(entry);
    });
    redo_stack.set(Vec::new());
}

fn client_pct_from_rect(cx: f64, cy: f64, rect: [f64; 4]) -> (f64, f64) {
    let w = rect[2].max(1.0);
    let h = rect[3].max(1.0);
    let xp = (((cx - rect[0]) / w) * 100.0).clamp(0.5, 99.0);
    let yp = (((cy - rect[1]) / h) * 100.0).clamp(0.5, 99.0);
    (xp, yp)
}

fn marquee_rect(start: (f64, f64), cur: (f64, f64)) -> (f64, f64, f64, f64) {
    let x0 = start.0.min(cur.0).clamp(0.5, 98.0);
    let y0 = start.1.min(cur.1).clamp(0.5, 98.0);
    let x1 = start.0.max(cur.0).clamp(0.5, 99.5);
    let y1 = start.1.max(cur.1).clamp(0.5, 99.5);
    (x0, y0, (x1 - x0).max(0.5), (y1 - y0).max(0.5))
}

fn compute_drag_box(start: (f64, f64), end: (f64, f64), def_w: f64, def_h: f64) -> (f64, f64, f64, f64) {
    let dx = (end.0 - start.0).abs();
    let dy = (end.1 - start.1).abs();
    if dx < 1.5 && dy < 1.5 {
        (start.0.clamp(1.0, 95.0), start.1.clamp(1.0, 95.0), def_w, def_h)
    } else {
        let (x, y, w, h) = marquee_rect(start, end);
        (x, y, w.clamp(2.0, 98.0), h.clamp(1.5, 96.0))
    }
}

#[component]
pub fn PdfWorkbenchPanel(on_complete: EventHandler<String>) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();

    let nav_back = use_navigator();
    let mut top_mode = use_signal(|| TopMode::AllTools);
    let mut view = use_signal(|| WorkbenchView::Canvas);
    let mut left_drawer_open = use_signal(|| true);
    let mut right_drawer_open = use_signal(|| false);
    let mut right_panel = use_signal(|| RightPanel::Thumbnails);
    let mut canvas_tool = use_signal(|| CanvasTool::Select);

    let mut pdf_name = use_signal(String::new);
    let mut pdf_bytes = use_signal(Vec::<u8>::new);
    let mut blob_url = use_signal(String::new);
    let mut inspect_info = use_signal(|| None::<PdfInspectResponse>);
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut out_file = use_signal(|| None::<String>);

    // High-DPI Rendered Canvas State (PyMuPDF)
    let mut current_page = use_signal(|| 1usize);
    let mut canvas_zoom = use_signal(|| 1.25_f64);
    let mut reader_zoom = use_signal(|| 1.5_f64);
    let mut reader_fullscreen = use_signal(|| true);
    let mut canvas_fit_width = use_signal(|| true);
    let mut canvas_rotate = use_signal(|| 0i32);
    let mut page_image = use_signal(String::new);
    let mut continuous_pages = use_signal(HashMap::<usize, String>::new);
    let page_rendering = use_signal(|| false);
    let mut thumbs = use_signal(HashMap::<usize, String>::new);
    let mut hidden_layers = use_signal(Vec::<String>::new);
    let mut thumb_zoom = use_signal(|| 100i32);
    let mut toc_filter = use_signal(String::new);
    let mut read_layout = use_signal(|| ReadLayout::Continuous);
    let mut companion_page_image = use_signal(String::new);

    // Search State ("Find text or tools")
    let mut find_query = use_signal(String::new);
    let mut search_hits = use_signal(Vec::<PdfSearchMatch>::new);
    let mut search_idx = use_signal(|| 0usize);

    // Card Organization + Undo/Redo Stacks
    let mut cards = use_signal(Vec::<WorkbenchCard>::new);
    let mut initial_cards = use_signal(Vec::<WorkbenchCard>::new);
    let mut undo_stack = use_signal(Vec::<CardHistoryEntry>::new);
    let mut redo_stack = use_signal(Vec::<CardHistoryEntry>::new);
    let preserve_history_on_reload = use_signal(|| false);
    let mut next_uid = use_signal(|| 1usize);
    let mut selected_idx = use_signal(|| 0usize);

    // Interactive Markup & Text State
    let mut markup_items = use_signal(Vec::<PdfMarkupItem>::new);
    let mut mk_color = use_signal(|| "#facc15".to_string());
    let mut mk_text = use_signal(|| "Review note".to_string());
    let mut mk_w = use_signal(|| 32.0_f64);
    let mut mk_h = use_signal(|| 5.0_f64);
    let mut inline_font_size = use_signal(|| 12i32);
    let mut inline_whiteout = use_signal(|| false);

    // Calibrated 2D Measure Tool State
    let mut measure_start = use_signal(|| None::<(f64, f64)>);
    let mut measurements = use_signal(Vec::<MeasureEntry>::new);

    // Security & Metadata State
    let mut meta_title = use_signal(String::new);
    let mut meta_author = use_signal(String::new);
    let mut meta_subject = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut remove_pwd = use_signal(|| false);
    let mut clean_rewrite = use_signal(|| true);

    // Compress Stats & Split State
    let mut compress_stats = use_signal(|| None::<(u64, u64, String)>);
    let mut split_chunk = use_signal(|| 1usize);
    let mut output_name = use_signal(String::new);
    let mut sign_initial_mode = use_signal(|| "signature");

    // Compare Files State
    let mut cmp_other_name = use_signal(String::new);
    let mut cmp_other_bytes = use_signal(Vec::<u8>::new);
    let mut cmp_result = use_signal(|| None::<PdfCompareResponse>);
    let mut cmp_page_idx = use_signal(|| 0usize);

    // Prepare & Fill Form State
    let form_fields = use_signal(Vec::<PdfFormWidget>::new);
    let mut fill_map = use_signal(HashMap::<String, String>::new);
    let mut new_fields = use_signal(Vec::<PdfNewFormField>::new);
    let mut new_f_name = use_signal(|| "full_name".to_string());
    let mut new_f_kind = use_signal(|| "text".to_string());
    let mut new_f_x = use_signal(|| 14.0_f64);
    let mut new_f_y = use_signal(|| 22.0_f64);
    let mut new_f_w = use_signal(|| 28.0_f64);
    let mut new_f_h = use_signal(|| 4.5_f64);
    let mut new_f_val = use_signal(String::new);
    let mut form_flatten = use_signal(|| false);
    let forms_loading = use_signal(|| false);

    // Canvas & Form Rubber-Band Marquee Drag State
    let mut canvas_drag_active = use_signal(|| false);
    let mut canvas_drag_rect = use_signal(|| None::<[f64; 4]>);
    let mut canvas_drag_start = use_signal(|| None::<(f64, f64)>);
    let mut canvas_drag_cur = use_signal(|| None::<(f64, f64)>);

    let mut form_drag_active = use_signal(|| false);
    let mut form_drag_rect = use_signal(|| None::<[f64; 4]>);
    let mut form_drag_start = use_signal(|| None::<(f64, f64)>);
    let mut form_drag_cur = use_signal(|| None::<(f64, f64)>);

    // Certificate Signing State
    let cert_sigs = use_signal(Vec::<PdfSignatureInfo>::new);
    let mut cert_pfx_name = use_signal(String::new);
    let mut cert_pfx_bytes = use_signal(|| None::<Vec<u8>>);
    let mut cert_pfx_pwd = use_signal(String::new);
    let mut cert_signer = use_signal(|| "FastMojo Signer".to_string());
    let mut cert_reason = use_signal(|| "Approved".to_string());
    let mut cert_location = use_signal(|| "Local Device".to_string());

    // PDF/A Standards State
    let mut standards_report = use_signal(|| None::<PdfStandardsResponse>);

    // Guided Actions Pipeline State
    let mut pipe_stamp = use_signal(|| true);
    let mut pipe_stamp_txt = use_signal(|| "CONFIDENTIAL".to_string());
    let mut pipe_numbers = use_signal(|| true);
    let mut pipe_standards = use_signal(|| true);
    let mut pipe_compress = use_signal(|| true);
    let mut pipe_encrypt = use_signal(|| false);
    let mut pipe_pwd = use_signal(String::new);
    let mut pipe_log = use_signal(Vec::<String>::new);

    let load_sigs = {
        let api = api.clone();
        move || {
            let api = api.clone();
            let fname = pdf_name();
            let bytes = pdf_bytes.read().clone();
            let pwd = password();
            if bytes.is_empty() {
                return;
            }
            let mut cs = cert_sigs;
            let mut ts = toast;
            spawn(async move {
                match api.pdf_cert_inspect(&fname, bytes, &pwd).await {
                    Ok(res) if res.success => cs.set(res.signatures),
                    Ok(res) => ts.error(res.error.unwrap_or_else(|| "Inspect failed".to_string())),
                    Err(e) => ts.error(e),
                }
            });
        }
    };

    let load_forms = {
        let api = api.clone();
        move || {
            let api = api.clone();
            let fname = pdf_name();
            let bytes = pdf_bytes.read().clone();
            let pwd = password();
            if bytes.is_empty() {
                return;
            }
            let mut fl = forms_loading;
            let mut ff = form_fields;
            let mut fm = fill_map;
            let mut ts = toast;
            fl.set(true);
            spawn(async move {
                match api.pdf_forms_inspect(&fname, bytes, &pwd).await {
                    Ok(res) if res.success => {
                        let mut m = HashMap::new();
                        for f in &res.fields {
                            m.insert(f.name.clone(), f.value.clone());
                        }
                        fm.set(m);
                        ff.set(res.fields);
                    }
                    Ok(res) => ts.error(res.error.unwrap_or_else(|| "Form inspect failed".to_string())),
                    Err(e) => ts.error(e),
                }
                fl.set(false);
            });
        }
    };

    let card_len = cards.read().len();
    let has_pdf = !pdf_bytes.read().is_empty();
    let is_dirty = !markup_items.read().is_empty()
        || (*cards.read() != *initial_cards.read() && !cards.read().is_empty());

    // Lightweight crash-recovery autosave (staged markups + card plan only; never caches decrypted PDF bytes).
    use_effect(move || {
        let name = pdf_name();
        if name.is_empty() {
            return;
        }
        let mk = markup_items.read().clone();
        let cur_cards = cards.read().clone();
        let init_cards = initial_cards.read().clone();
        let dirty = !mk.is_empty() || (cur_cards != init_cards && !cur_cards.is_empty());
        let key_json = serde_json::to_string(&format!("fma_pdf_autosave_{name}")).unwrap_or_else(|_| "\"\"".into());
        if dirty {
            let plan: Vec<PdfPageCardPlan> = cur_cards
                .iter()
                .map(|c| PdfPageCardPlan {
                    source_page: c.source_page,
                    rotate: c.rotate,
                })
                .collect();
            let payload = serde_json::json!({
                "name": name,
                "markups": mk,
                "card_plan": plan,
            });
            let payload_json = serde_json::to_string(&payload.to_string()).unwrap_or_else(|_| "\"{}\"".into());
            let _ = document::eval(&format!(
                "try {{ localStorage.setItem({key_json}, {payload_json}); }} catch (_) {{}}"
            ));
        } else {
            let _ = document::eval(&format!(
                "try {{ localStorage.removeItem({key_json}); }} catch (_) {{}}"
            ));
        }
    });

    let active_ext_pdf = if has_pdf {
        Some((pdf_name(), pdf_bytes.read().clone()))
    } else {
        None
    };

    // Helper: render active page PNG via PyMuPDF
    let render_active_page = {
        let api = api.clone();
        move |target_pg: usize, z: f64| {
            let api = api.clone();
            let fname = pdf_name();
            let bytes = pdf_bytes.read().clone();
            let pwd = password();
            let hidden = hidden_layers.read().clone();
            if bytes.is_empty() {
                return;
            }
            let mut pr = page_rendering;
            let mut pimg = page_image;
            let mut cimg = companion_page_image;
            let layout_now = read_layout();
            let total_pgs = cards.read().len().max(1);
            let render_z = pdf_render_zoom(z);
            pr.set(true);
            spawn(async move {
                if let Ok(res) = api.pdf_render_page(&fname, bytes.clone(), target_pg, render_z, &pwd, &hidden).await {
                    if res.success && !res.image.is_empty() {
                        pimg.set(res.image);
                    }
                }
                if layout_now == ReadLayout::TwoUp && target_pg < total_pgs {
                    if let Ok(res2) = api.pdf_render_page(&fname, bytes, target_pg + 1, render_z, &pwd, &hidden).await {
                        if res2.success && !res2.image.is_empty() {
                            cimg.set(res2.image);
                        }
                    }
                } else {
                    cimg.set(String::new());
                }
                pr.set(false);
            });
        }
    };

    // Helper: inspect + hydrate cards + render page 1 + load thumbnails
    let load_document_data = {
        let api = api.clone();
        move |fname: String, raw: Vec<u8>, pwd: String| {
            let api = api.clone();
            let z = pdf_render_zoom(canvas_zoom());
            let target_pg = current_page().max(1);
            let mut inspect_sig = inspect_info;
            let mut toast_sig = toast;
            let mut pr = page_rendering;
            let mut pimg = page_image;
            let mut th_sig = thumbs;
            let mut cont_sig = continuous_pages;
            let mut hl_sig = hidden_layers;
            let mut ph_sig = preserve_history_on_reload;
            let keep_history = ph_sig();
            ph_sig.set(false);
            hl_sig.set(Vec::new());
            spawn(async move {
                match api.pdf_inspect_with_password(&fname, raw.clone(), &pwd).await {
                    Ok(info) => {
                        let enc_locked = info.encrypted && info.page_count == 0;
                        inspect_sig.set(Some(info.clone()));
                        hydrate_from_inspect(
                            info,
                            cards,
                            initial_cards,
                            undo_stack,
                            redo_stack,
                            next_uid,
                            selected_idx,
                            current_page,
                            meta_title,
                            meta_author,
                            meta_subject,
                            keep_history,
                        );
                        if enc_locked {
                            toast_sig.info("PDF is encrypted — enter password to unlock.");
                            return;
                        }
                        let pg_now = current_page().max(1);
                        pr.set(true);
                        if let Ok(r) = api.pdf_render_page(&fname, raw.clone(), pg_now, z, &pwd, &[]).await {
                            if r.success {
                                pimg.set(r.image);
                            }
                        }
                        pr.set(false);

                        if let Ok(th) = api.pdf_thumbnails(&fname, raw.clone(), 40, &pwd).await {
                            if th.success {
                                let mut map = HashMap::new();
                                for t in th.thumbnails {
                                    map.insert(t.page, t.image);
                                }
                                th_sig.set(map);
                            }
                        }
                        // Pre-render crisp HiDPI pages (up to 12) for continuous scroll so non-active pages are sharp.
                        let mut crisp_map: HashMap<usize, String> = HashMap::new();
                        cont_sig.set(HashMap::new());
                        let page_total = info.page_count.max(1).min(12);
                        let crisp_z = z.max(1.35);
                        for pg_k in 1..=page_total {
                            if let Ok(rp) = api.pdf_render_page(&fname, raw.clone(), pg_k, crisp_z, &pwd, &[]).await {
                                if rp.success && !rp.image.is_empty() {
                                    crisp_map.insert(pg_k, rp.image);
                                    cont_sig.set(crisp_map.clone());
                                }
                            }
                        }
                    }
                    Err(err) => toast_sig.error(err),
                }
                let _ = target_pg;
            });
        }
    };

    // Reload saved PDF into Workbench after Sign/Organize/Security/Markup exports
    let sync_saved_output = {
        let api = api.clone();
        let load_doc = load_document_data.clone();
        move |saved_filename: String| {
            let mut out_sig = out_file;
            out_sig.set(Some(saved_filename.clone()));
            on_complete.call(saved_filename.clone());
            if !saved_filename.to_lowercase().ends_with(".pdf") {
                return;
            }
            let api = api.clone();
            let load_doc = load_doc.clone();
            let pwd = password();
            let mut pname_sig = pdf_name;
            let mut pbytes_sig = pdf_bytes;
            let mut burl_sig = blob_url;
            let mut ph_sig = preserve_history_on_reload;
            spawn(async move {
                if let Ok(raw) = api.download_converted_bytes(&saved_filename).await {
                    pname_sig.set(saved_filename.clone());
                    pbytes_sig.set(raw.clone());
                    if !raw.is_empty() {
                        let byte_json = serde_json::to_string(&raw).unwrap_or_else(|_| "[]".to_string());
                        let mut ev = document::eval(&format!(
                            "const u8 = new Uint8Array({byte_json});
                             if (window.__pdfcraft_blob) URL.revokeObjectURL(window.__pdfcraft_blob);
                             window.__pdfcraft_blob = URL.createObjectURL(new Blob([u8], {{ type: 'application/pdf' }}));
                             dioxus.send(window.__pdfcraft_blob);"
                        ));
                        if let Ok(burl) = ev.recv::<String>().await {
                            burl_sig.set(burl);
                        }
                    }
                    ph_sig.set(true);
                    load_doc(saved_filename, raw, pwd);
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

    let active_pg = current_page().clamp(1, card_len.max(1));
    let active_pg_dims = cards
        .read()
        .get(active_pg.saturating_sub(1))
        .map(|c| (c.width, c.height))
        .unwrap_or((612.0, 792.0));

    let q_filter = find_query().trim().to_lowercase();
    let visible_tools: Vec<&'static PaletteToolDef> = ALL_PALETTE_TOOLS
        .iter()
        .filter(|t| {
            q_filter.is_empty()
                || t.label.to_lowercase().contains(&q_filter)
                || t.hint.to_lowercase().contains(&q_filter)
        })
        .collect();

    let reader_page_count = inspect_info
        .read()
        .as_ref()
        .map(|i| i.page_count)
        .unwrap_or(0)
        .max(card_len)
        .max(1);
    let reader_pg = current_page().clamp(1, reader_page_count);
    let reader_zoom_pct = (reader_zoom() * 100.0).round() as i32;
    let reader_page_px = (active_pg_dims.0 * reader_zoom()).clamp(320.0, 2200.0);
    let reader_go = {
        let render_fn = render_active_page.clone();
        Callback::new(move |target: usize| {
            let total = inspect_info
                .read()
                .as_ref()
                .map(|i| i.page_count)
                .unwrap_or(0)
                .max(cards.read().len())
                .max(1);
            let pg = target.clamp(1, total);
            current_page.set(pg);
            render_fn(pg, reader_zoom());
        })
    };
    let reader_zoom_by = {
        let render_fn = render_active_page.clone();
        Callback::new(move |delta: f64| {
            let nz = (reader_zoom() + delta).clamp(0.75, 3.0);
            reader_zoom.set(nz);
            render_fn(current_page().max(1), nz);
        })
    };
    let reader_close = {
        let render_fn = render_active_page.clone();
        Callback::new(move |_: ()| {
            view.set(WorkbenchView::Canvas);
            render_fn(current_page().max(1), canvas_zoom());
        })
    };
    // Top-bar Back button: closes the full-screen PDF overlay when a document is
    // open, otherwise returns to the Home workspace.
    let pdf_back = {
        let nav_c = nav_back.clone();
        Callback::new(move |_: ()| {
            if pdf_bytes.read().is_empty() {
                nav_c.push(crate::app::Route::Home {});
                return;
            }
            pdf_name.set(String::new());
            pdf_bytes.set(Vec::new());
            page_image.set(String::new());
            companion_page_image.set(String::new());
            thumbs.set(HashMap::new());
            cards.set(Vec::new());
            initial_cards.set(Vec::new());
            undo_stack.set(Vec::new());
            redo_stack.set(Vec::new());
            markup_items.set(Vec::new());
            measurements.set(Vec::new());
            search_hits.set(Vec::new());
            search_idx.set(0);
            current_page.set(1);
            selected_idx.set(0);
            inspect_info.set(None);
            out_file.set(None);
            view.set(WorkbenchView::Canvas);
            top_mode.set(TopMode::AllTools);
            let _ = document::eval(
                "if (window.__pdfcraft_blob) { URL.revokeObjectURL(window.__pdfcraft_blob); window.__pdfcraft_blob = null; }",
            );
        })
    };

    rsx! {
        div { class: if has_pdf { "pdfcraft-workbench acrobat-shell has-open-pdf" } else { "pdfcraft-workbench acrobat-shell" },
            // Row 1: Acrobat Document Tab + Action Chrome Bar
            div { class: "acrobat-top-bar",
                div { class: "acrobat-top-left",
                    button {
                        class: "icon-button acrobat-back-btn",
                        r#type: "button",
                        title: if has_pdf { "Close PDF" } else { "Back to Home" },
                        aria_label: if has_pdf { "Close PDF" } else { "Back to Home" },
                        onclick: move |_| pdf_back.call(()),
                        Icon { kind: IconKind::ChevronLeft, size: 18 }
                    }
                    label { class: "btn-primary sm", r#for: "pdfcraft-open-input",
                        Icon { kind: IconKind::Upload, size: 14 }
                        span { if has_pdf { "Open PDF" } else { "+ Open PDF" } }
                    }
                    input {
                        class: "sr-only",
                        id: "pdfcraft-open-input",
                        r#type: "file",
                        accept: ".pdf",
                        onchange: {
                            let load_doc = load_document_data.clone();
                            move |e| {
                                if let Some(f) = e.files().into_iter().next() {
                                    let fname = f.name();
                                    let load_doc = load_doc.clone();
                                    out_file.set(None);
                                    markup_items.set(Vec::new());
                                    search_hits.set(Vec::new());
                                    measurements.set(Vec::new());
                                    compress_stats.set(None);
                                    current_page.set(1);
                                    spawn(async move {
                                        if let Ok(b) = f.read_bytes().await {
                                            let raw = b.to_vec();
                                            pdf_name.set(fname.clone());
                                            pdf_bytes.set(raw.clone());
                                            output_name.set(format!(
                                                "{}_studio",
                                                fname.trim_end_matches(".pdf").trim_end_matches(".PDF")
                                            ));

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
                                            load_doc(fname.clone(), raw, password());
                                            view.set(WorkbenchView::Canvas);
                                            toast.success(format!("Opened {fname}"));
                                        }
                                    });
                                }
                            }
                        },
                    }

                    if has_pdf {
                        div { class: "acrobat-doc-tab active",
                            title: if is_dirty { "Unsaved changes (autosaved locally)" } else { "Saved" },
                            Icon { kind: IconKind::File, size: 14 }
                            span { class: "acrobat-doc-name", title: "{pdf_name}", "{pdf_name}" }
                            if is_dirty {
                                span {
                                    style: "color:#fbbf24;font-size:10px;line-height:1;margin-left:2px;",
                                    title: "Unsaved changes",
                                    "●"
                                }
                            }
                            span { class: "acrobat-doc-pages", "{card_len}p" }
                        }
                    }
                }

                // Mode Navigation Links (Acrobat top strip: All tools | Read | Edit | Convert | E-Sign)
                nav { class: "acrobat-mode-nav",
                    button {
                        class: if top_mode() == TopMode::AllTools && left_drawer_open() { "acrobat-mode-link active" } else { "acrobat-mode-link" },
                        onclick: move |_| {
                            top_mode.set(TopMode::AllTools);
                            let next = !left_drawer_open();
                            left_drawer_open.set(next);
                        },
                        "All tools"
                    }
                    button {
                        class: if top_mode() == TopMode::Read { "acrobat-mode-link active" } else { "acrobat-mode-link" },
                        onclick: move |_| {
                            top_mode.set(TopMode::Read);
                            canvas_tool.set(CanvasTool::Select);
                            view.set(WorkbenchView::Canvas);
                        },
                        "Read"
                    }
                    button {
                        class: if top_mode() == TopMode::Edit { "acrobat-mode-link active" } else { "acrobat-mode-link" },
                        onclick: move |_| {
                            top_mode.set(TopMode::Edit);
                            if canvas_tool() == CanvasTool::Select {
                                canvas_tool.set(CanvasTool::Text);
                            }
                            view.set(WorkbenchView::Canvas);
                        },
                        "Edit"
                    }
                    button {
                        class: if top_mode() == TopMode::Convert { "acrobat-mode-link active" } else { "acrobat-mode-link" },
                        onclick: move |_| {
                            top_mode.set(TopMode::Convert);
                            view.set(WorkbenchView::Cards);
                        },
                        "Organize & Convert"
                    }
                    button {
                        class: if top_mode() == TopMode::ESign { "acrobat-mode-link active" } else { "acrobat-mode-link" },
                        onclick: move |_| {
                            top_mode.set(TopMode::ESign);
                            sign_initial_mode.set("signature");
                            view.set(WorkbenchView::SignText);
                        },
                        "E-Sign"
                    }
                }

                // Right Utilities: Find text/tools + Save Markups / Cards + Download
                div { class: "acrobat-top-right",
                    div { class: "acrobat-find-box",
                        Icon { kind: IconKind::Search, size: 13 }
                        input {
                            class: "acrobat-find-input",
                            placeholder: "Find text or tools…",
                            value: "{find_query}",
                            oninput: move |e| find_query.set(e.value()),
                            onkeydown: {
                                let api = api.clone();
                                let render_fn = render_active_page.clone();
                                move |e: KeyboardEvent| {
                                    if e.key() == Key::Enter && has_pdf {
                                        let api = api.clone();
                                        let render_fn = render_fn.clone();
                                        let fname = pdf_name();
                                        let bytes = pdf_bytes.read().clone();
                                        let q = find_query();
                                        let pwd = password();
                                        spawn(async move {
                                            match api.pdf_search(&fname, bytes, &q, &pwd).await {
                                                Ok(res) if res.success => {
                                                    let cnt = res.matches.len();
                                                    let first_pg = res.matches.first().map(|m| m.page);
                                                    search_hits.set(res.matches);
                                                    search_idx.set(0);
                                                    if let Some(pg) = first_pg {
                                                        current_page.set(pg);
                                                        view.set(WorkbenchView::Canvas);
                                                        render_fn(pg, canvas_zoom());
                                                        toast.info(format!("Found {cnt} match(es) for \"{q}\""));
                                                    } else if !q.trim().is_empty() {
                                                        toast.info("No text matches found (tools matching filter remain shown).");
                                                    }
                                                }
                                                Ok(res) => toast.error(res.error.unwrap_or_else(|| "Search failed".to_string())),
                                                Err(err) => toast.error(err),
                                            }
                                        });
                                    }
                                }
                            },
                        }
                        if !search_hits.read().is_empty() {
                            span { class: "acrobat-find-count", "{search_idx() + 1}/{search_hits.read().len()}" }
                            button {
                                class: "icon-button xs",
                                title: "Next match",
                                onclick: {
                                    let render_fn = render_active_page.clone();
                                    move |_| {
                                        let len = search_hits.read().len();
                                        if len > 0 {
                                            let nxt = (search_idx() + 1) % len;
                                            search_idx.set(nxt);
                                            if let Some(m) = search_hits.read().get(nxt) {
                                                let pg = m.page;
                                                current_page.set(pg);
                                                view.set(WorkbenchView::Canvas);
                                                render_fn(pg, canvas_zoom());
                                            }
                                        }
                                    }
                                },
                                Icon { kind: IconKind::ChevronRight, size: 12 }
                            }
                        }
                    }

                    if !markup_items.read().is_empty() && has_pdf {
                        button {
                            class: "button primary sm",
                            disabled: busy(),
                            onclick: {
                                let api = api.clone();
                                let sync_out = sync_saved_output.clone();
                                move |_| {
                                    let api = api.clone();
                                    let sync_out = sync_out.clone();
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
                                                markup_items.set(Vec::new());
                                                sync_out(out.clone());
                                                toast.success(format!("Applied markups & saved: {out}"));
                                            }
                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Markup failed".to_string())),
                                            Err(e) => toast.error(e),
                                        }
                                        busy.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Save, size: 14 }
                            span { "Apply ({markup_items.read().len()})" }
                        }
                    } else if view() == WorkbenchView::Cards && has_pdf {
                        {
                            let undo_label = undo_stack
                                .read()
                                .last()
                                .map(|e| format!("↶ Undo {}", e.label))
                                .unwrap_or_else(|| "↶ Undo".to_string());
                            let redo_label = redo_stack
                                .read()
                                .last()
                                .map(|e| format!("↷ Redo {}", e.label))
                                .unwrap_or_else(|| "↷ Redo".to_string());
                            rsx! {
                                button {
                                    class: "button secondary sm",
                                    disabled: undo_stack.read().is_empty(),
                                    title: "{undo_label}",
                                    onclick: move |_| {
                                        if let Some(prev) = undo_stack.with_mut(|st| st.pop()) {
                                            let cur = cards.read().clone();
                                            redo_stack.with_mut(|r| {
                                                r.push(CardHistoryEntry {
                                                    label: prev.label.clone(),
                                                    cards: cur,
                                                });
                                            });
                                            cards.set(prev.cards);
                                        }
                                    },
                                    "{undo_label}"
                                }
                                button {
                                    class: "button secondary sm",
                                    disabled: redo_stack.read().is_empty(),
                                    title: "{redo_label}",
                                    onclick: move |_| {
                                        if let Some(next) = redo_stack.with_mut(|r| r.pop()) {
                                            let cur = cards.read().clone();
                                            undo_stack.with_mut(|st| {
                                                st.push(CardHistoryEntry {
                                                    label: next.label.clone(),
                                                    cards: cur,
                                                });
                                            });
                                            cards.set(next.cards);
                                        }
                                    },
                                    "{redo_label}"
                                }
                            }
                        }
                        button {
                            class: "button primary sm",
                            disabled: busy() || card_len == 0,
                            onclick: {
                                let api = api.clone();
                                let sync_out = sync_saved_output.clone();
                                move |_| {
                                    let api = api.clone();
                                    let sync_out = sync_out.clone();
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
                                                sync_out(out.clone());
                                                toast.success(format!("Saved organized PDF: {out}"));
                                            }
                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Save failed".to_string())),
                                            Err(e) => toast.error(e),
                                        }
                                        busy.set(false);
                                    });
                                }
                            },
                            Icon { kind: IconKind::Save, size: 14 }
                            span { "Save Pages" }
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
                    span { class: "file-drop-blueprint",
                        BlueprintGraphic { kind: BlueprintKind::DropStack }
                    }
                    strong { "Open a PDF in Acrobat Studio Workbench" }
                    span { class: "file-drop-subtext",
                        "High-DPI PyMuPDF canvas, click-to-place Highlight / Sticky Notes / Text / E-Signature, Permanent Structural Redaction, 2D Measurement (CSV), Bookmarks, Page Cards, AES-256 Security, and Compress."
                    }
                }
            } else if is_locked {
                div { class: "pdf-subcard",
                    h3 { "Encrypted PDF Detected" }
                    p { class: "status-text", "Enter the document password to unlock rendering, text search, cards, and editing." }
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
                                let load_doc = load_document_data.clone();
                                move |_| {
                                    load_doc(pdf_name(), pdf_bytes.read().clone(), password());
                                }
                            },
                            Icon { kind: IconKind::Unlock, size: 14 }
                            span { "Unlock PDF" }
                        }
                    }
                }
            } else {
                // Main 4-Zone Acrobat Darkroom Studio Workspace
                div { class: "acrobat-studio-grid",
                    // 1. Left Collapsible "All tools" Drawer
                    if left_drawer_open() {
                        aside { class: "acrobat-tools-drawer",
                            div { class: "acrobat-drawer-head",
                                strong { "All tools" }
                                button {
                                    class: "icon-button xs",
                                    title: "Collapse tools drawer",
                                    onclick: move |_| left_drawer_open.set(false),
                                    Icon { kind: IconKind::Close, size: 13 }
                                }
                            }
                            div { class: "acrobat-tools-list",
                                for item in visible_tools {
                                    {
                                        let tid = item.id;
                                        let icon_kind = item.icon;
                                        let cls = item.color_cls;
                                        let load_forms_item = load_forms.clone();
                                        let load_sigs_item = load_sigs.clone();
                                        let render_reader_item = render_active_page.clone();
                                        let is_active = match tid {
                                            "edit_pdf" => view() == WorkbenchView::Canvas && canvas_tool() == CanvasTool::Text,
                                            "export_pdf" => view() == WorkbenchView::Cards,
                                            "combine" => view() == WorkbenchView::Organize,
                                            "esign" => view() == WorkbenchView::SignText,
                                            "ocr" => view() == WorkbenchView::Ocr,
                                            "protect" => view() == WorkbenchView::Security,
                                            "redact" => view() == WorkbenchView::Canvas && canvas_tool() == CanvasTool::Redact,
                                            "compress" => view() == WorkbenchView::Compress,
                                            "comments" => view() == WorkbenchView::Canvas && canvas_tool() == CanvasTool::Comment,
                                            "highlight" => view() == WorkbenchView::Canvas && canvas_tool() == CanvasTool::Highlight,
                                            "stamp" => view() == WorkbenchView::Canvas && canvas_tool() == CanvasTool::Stamp,
                                            "measure" => view() == WorkbenchView::Canvas && canvas_tool() == CanvasTool::Measure,
                                            "forms" => view() == WorkbenchView::Forms,
                                            "compare" => view() == WorkbenchView::Compare,
                                            "certificate" => view() == WorkbenchView::Certificates,
                                            "standards" => view() == WorkbenchView::Standards,
                                            "guided" => view() == WorkbenchView::Guided,
                                            "split" => view() == WorkbenchView::SplitZip,
                                            "reader" => view() == WorkbenchView::Reader,
                                            _ => false,
                                        };
                                        rsx! {
                                            button {
                                                key: "{tid}",
                                                class: if is_active { "acrobat-tool-row active" } else { "acrobat-tool-row" },
                                                onclick: move |_| {
                                                    match tid {
                                                        "edit_pdf" => {
                                                            top_mode.set(TopMode::Edit);
                                                            canvas_tool.set(CanvasTool::Text);
                                                            view.set(WorkbenchView::Canvas);
                                                        }
                                                        "export_pdf" => {
                                                            top_mode.set(TopMode::Convert);
                                                            view.set(WorkbenchView::Cards);
                                                        }
                                                        "combine" => {
                                                            top_mode.set(TopMode::Convert);
                                                            view.set(WorkbenchView::Organize);
                                                        }
                                                        "esign" => {
                                                            top_mode.set(TopMode::ESign);
                                                            sign_initial_mode.set("signature");
                                                            view.set(WorkbenchView::SignText);
                                                        }
                                                        "ocr" => view.set(WorkbenchView::Ocr),
                                                        "protect" => view.set(WorkbenchView::Security),
                                                        "redact" => {
                                                            top_mode.set(TopMode::Edit);
                                                            canvas_tool.set(CanvasTool::Redact);
                                                            view.set(WorkbenchView::Canvas);
                                                        }
                                                        "compress" => view.set(WorkbenchView::Compress),
                                                        "comments" => {
                                                            top_mode.set(TopMode::Edit);
                                                            canvas_tool.set(CanvasTool::Comment);
                                                            mk_color.set("#fef3c7".to_string());
                                                            view.set(WorkbenchView::Canvas);
                                                        }
                                                        "highlight" => {
                                                            top_mode.set(TopMode::Edit);
                                                            canvas_tool.set(CanvasTool::Highlight);
                                                            mk_color.set("#facc15".to_string());
                                                            view.set(WorkbenchView::Canvas);
                                                        }
                                                        "stamp" => {
                                                            top_mode.set(TopMode::Edit);
                                                            canvas_tool.set(CanvasTool::Stamp);
                                                            mk_color.set("#dc2626".to_string());
                                                            mk_text.set("CONFIDENTIAL".to_string());
                                                            view.set(WorkbenchView::Canvas);
                                                        }
                                                        "measure" => {
                                                            top_mode.set(TopMode::Edit);
                                                            canvas_tool.set(CanvasTool::Measure);
                                                            measure_start.set(None);
                                                            right_panel.set(RightPanel::Measurements);
                                                            right_drawer_open.set(true);
                                                            view.set(WorkbenchView::Canvas);
                                                        }
                                                        "forms" => {
                                                            view.set(WorkbenchView::Forms);
                                                            load_forms_item();
                                                        }
                                                        "compare" => {
                                                            cmp_page_idx.set(0);
                                                            view.set(WorkbenchView::Compare);
                                                        }
                                                        "certificate" => {
                                                            view.set(WorkbenchView::Certificates);
                                                            load_sigs_item();
                                                        }
                                                        "standards" => {
                                                            standards_report.set(None);
                                                            view.set(WorkbenchView::Standards);
                                                        }
                                                        "guided" => {
                                                            view.set(WorkbenchView::Guided);
                                                        }
                                                        "split" => view.set(WorkbenchView::SplitZip),
                                                        "reader" => {
                                                            top_mode.set(TopMode::AllTools);
                                                            reader_fullscreen.set(true);
                                                            view.set(WorkbenchView::Reader);
                                                            render_reader_item(current_page().max(1), reader_zoom());
                                                        }
                                                        _ => {}
                                                    }
                                                },
                                                span { class: "acrobat-tool-ico {cls}",
                                                    Icon { kind: icon_kind, size: 15 }
                                                }
                                                div { class: "acrobat-tool-meta",
                                                    span { class: "acrobat-tool-name", "{item.label}" }
                                                    span { class: "acrobat-tool-hint", "{item.hint}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 2. Center Darkroom Stage (Canvas + Floating HUD Pill or Dedicated Panel)
                    div { class: "acrobat-center-stage",
                        if view() == WorkbenchView::Canvas {
                            // Top Canvas Micro-Toolbar (Context parameters for selected interactive tool)
                            div { class: "acrobat-canvas-subbar",
                                span { class: "acrobat-active-tool-badge",
                                    "Tool: {canvas_tool().label()}"
                                }
                                if canvas_tool() == CanvasTool::Text {
                                    input {
                                        class: "input xs",
                                        placeholder: "Text to insert on click…",
                                        value: "{mk_text}",
                                        oninput: move |e| mk_text.set(e.value()),
                                    }
                                    input {
                                        class: "input xs",
                                        r#type: "number",
                                        style: "width: 66px;",
                                        min: "8",
                                        max: "48",
                                        value: "{inline_font_size}",
                                        oninput: move |e| if let Ok(v) = e.value().parse::<i32>() { inline_font_size.set(v.clamp(8, 48)); },
                                    }
                                    label { class: "pdf-toggle-check",
                                        input { r#type: "checkbox", checked: inline_whiteout(), onchange: move |e| inline_whiteout.set(e.checked()) }
                                        span { "Whiteout bg" }
                                    }
                                } else if matches!(canvas_tool(), CanvasTool::Comment | CanvasTool::Stamp) {
                                    input {
                                        class: "input xs",
                                        placeholder: if canvas_tool() == CanvasTool::Stamp { "Stamp label (e.g. APPROVED)" } else { "Sticky note text…" },
                                        value: "{mk_text}",
                                        oninput: move |e| mk_text.set(e.value()),
                                    }
                                } else if matches!(canvas_tool(), CanvasTool::Highlight | CanvasTool::Redact) {
                                    span { class: "acrobat-hint-txt",
                                        if canvas_tool() == CanvasTool::Redact {
                                            "Click anywhere on the page to mark a permanent text-erasing redaction box."
                                        } else {
                                            "Click anywhere on the page to place a highlight strip ({mk_w():.0}% × {mk_h():.0}%)."
                                        }
                                    }
                                } else if canvas_tool() == CanvasTool::Measure {
                                    span { class: "acrobat-hint-txt",
                                        if measure_start().is_some() {
                                            "Click second point to finish 2D measurement…"
                                        } else {
                                            "Click start point on the PDF sheet to measure in pt / mm / in."
                                        }
                                    }
                                } else {
                                    span { class: "acrobat-hint-txt",
                                        "Click left tools or the floating pill to annotate, redact, measure, or press Ctrl+F / Enter above to search."
                                    }
                                }

                                if matches!(canvas_tool(), CanvasTool::Highlight | CanvasTool::Text | CanvasTool::Stamp) {
                                    div { class: "sig-ink-colors",
                                        for &(hex, cname) in &[("#facc15", "Yellow"), ("#4ade80", "Mint"), ("#3b82f6", "Blue"), ("#dc2626", "Red"), ("#111827", "Ink")] {
                                            button {
                                                key: "c-{hex}",
                                                class: if mk_color() == hex { "sig-color-btn active" } else { "sig-color-btn" },
                                                style: "background: {hex};",
                                                title: "{cname}",
                                                onclick: move |_| mk_color.set(hex.to_string()),
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "acrobat-darkroom-viewport",
                                // Floating Acrobat Vertical Tool HUD Pill (inside canvas left edge)
                                div { class: "acrobat-floating-hud",
                                    for (tool_val, tip, ico) in [
                                        (CanvasTool::Select, "Select / Pan", IconKind::ArrowUpRight),
                                        (CanvasTool::Comment, "Sticky Comment", IconKind::File),
                                        (CanvasTool::Highlight, "Highlight Region", IconKind::Sliders),
                                        (CanvasTool::Text, "Add Text (Click to Place)", IconKind::Edit),
                                        (CanvasTool::Redact, "Permanent Structural Redact", IconKind::Trash),
                                        (CanvasTool::Stamp, "Stamp Badge", IconKind::Grip),
                                        (CanvasTool::Measure, "Measure 2D Distance (CSV)", IconKind::AspectRatio),
                                    ] {
                                        {
                                            let is_cur = canvas_tool() == tool_val;
                                            rsx! {
                                                button {
                                                    key: "{tip}",
                                                    class: if is_cur { "acrobat-hud-btn active" } else { "acrobat-hud-btn" },
                                                    title: "{tip}",
                                                    onclick: move |_| {
                                                        canvas_tool.set(tool_val);
                                                        measure_start.set(None);
                                                        if tool_val == CanvasTool::Redact {
                                                            mk_color.set("#000000".to_string());
                                                            mk_w.set(28.0);
                                                            mk_h.set(4.5);
                                                        } else if tool_val == CanvasTool::Stamp {
                                                            mk_color.set("#dc2626".to_string());
                                                            mk_text.set("APPROVED".to_string());
                                                            mk_w.set(22.0);
                                                            mk_h.set(6.0);
                                                        } else if tool_val == CanvasTool::Highlight {
                                                            mk_color.set("#facc15".to_string());
                                                            mk_w.set(34.0);
                                                            mk_h.set(4.0);
                                                        } else if tool_val == CanvasTool::Comment {
                                                            mk_color.set("#fef3c7".to_string());
                                                            mk_w.set(24.0);
                                                            mk_h.set(7.5);
                                                        }
                                                    },
                                                    Icon { kind: ico, size: 16 }
                                                }
                                            }
                                        }
                                    }
                                    div { class: "acrobat-hud-sep" }
                                    button {
                                        class: "acrobat-hud-btn",
                                        title: "Open E-Signature Pad",
                                        onclick: move |_| {
                                            top_mode.set(TopMode::ESign);
                                            sign_initial_mode.set("signature");
                                            view.set(WorkbenchView::SignText);
                                        },
                                        Icon { kind: IconKind::Check, size: 16 }
                                    }
                                }

                                // Centered PDF Document Sheet on Darkroom Backdrop
                                div {
                                    class: "acrobat-page-scroll",
                                    style: match read_layout() {
                                        ReadLayout::TwoUp => "display:flex;flex-direction:row;align-items:flex-start;justify-content:center;gap:14px;flex-wrap:nowrap;",
                                        ReadLayout::Continuous => "display:flex;flex-direction:column;align-items:center;gap:14px;",
                                        ReadLayout::Single => "",
                                    },
                                    if page_rendering() && page_image.read().is_empty() {
                                        div { class: "acrobat-loading-card", "Rendering high-DPI page {active_pg}…" }
                                    } else if !page_image.read().is_empty() {
                                        div {
                                            id: "acrobat-page-sheet",
                                            class: if canvas_tool() == CanvasTool::Select { "acrobat-page-sheet" } else { "acrobat-page-sheet tool-crosshair" },
                                            style: {
                                                let w_style = if read_layout() == ReadLayout::TwoUp {
                                                    "max-width: 47%; width: 47%; flex-shrink: 0;".to_string()
                                                } else if canvas_fit_width() {
                                                    "max-width: 780px; width: 94%;".to_string()
                                                } else {
                                                    let px = (active_pg_dims.0 * canvas_zoom()).clamp(320.0, 1450.0);
                                                    format!("width: {px:.0}px;")
                                                };
                                                format!("{w_style} transform: rotate({}deg);", canvas_rotate())
                                            },
                                            onmousedown: move |e: MouseEvent| {
                                                if canvas_tool() == CanvasTool::Select {
                                                    return;
                                                }
                                                let cx = e.client_coordinates().x;
                                                let cy = e.client_coordinates().y;
                                                canvas_drag_active.set(true);
                                                canvas_drag_rect.set(None);
                                                canvas_drag_start.set(None);
                                                canvas_drag_cur.set(None);
                                                spawn(async move {
                                                    let mut ev = document::eval(
                                                        "const r = document.getElementById('acrobat-page-sheet')?.getBoundingClientRect();
                                                         if (r && r.width > 0 && r.height > 0) {
                                                             dioxus.send([r.left, r.top, r.width, r.height]);
                                                         } else { dioxus.send(null); }"
                                                    );
                                                    if let Ok(Some(rect)) = ev.recv::<Option<[f64; 4]>>().await {
                                                        if canvas_drag_active() {
                                                            let pt = client_pct_from_rect(cx, cy, rect);
                                                            canvas_drag_rect.set(Some(rect));
                                                            canvas_drag_start.set(Some(pt));
                                                            canvas_drag_cur.set(Some(pt));
                                                        }
                                                    }
                                                });
                                            },
                                            onmousemove: move |e: MouseEvent| {
                                                if !canvas_drag_active() {
                                                    return;
                                                }
                                                if let Some(rect) = canvas_drag_rect() {
                                                    let pt = client_pct_from_rect(e.client_coordinates().x, e.client_coordinates().y, rect);
                                                    canvas_drag_cur.set(Some(pt));
                                                }
                                            },
                                            onmouseup: {
                                                let api = api.clone();
                                                let sync_out = sync_saved_output.clone();
                                                move |e: MouseEvent| {
                                                    let active_tool = canvas_tool();
                                                    if active_tool == CanvasTool::Select {
                                                        return;
                                                    }
                                                    let cx = e.client_coordinates().x;
                                                    let cy = e.client_coordinates().y;
                                                    let rect_opt = canvas_drag_rect();
                                                    let start_opt = canvas_drag_start();
                                                    canvas_drag_active.set(false);
                                                    canvas_drag_rect.set(None);
                                                    canvas_drag_start.set(None);
                                                    canvas_drag_cur.set(None);

                                                    let api = api.clone();
                                                    let sync_out = sync_out.clone();
                                                    let fname = pdf_name();
                                                    let bytes = pdf_bytes.read().clone();
                                                    let pwd = password();
                                                    let outn = output_name();
                                                    let cur_pg = active_pg;
                                                    let (pw_pt, ph_pt) = active_pg_dims;

                                                    spawn(async move {
                                                        let (start_pt, end_pt) = if let (Some(rect), Some(st)) = (rect_opt, start_opt) {
                                                            (st, client_pct_from_rect(cx, cy, rect))
                                                        } else {
                                                            let mut ev = document::eval(
                                                                "const r = document.getElementById('acrobat-page-sheet')?.getBoundingClientRect();
                                                                 if (r && r.width > 0 && r.height > 0) {
                                                                     dioxus.send([r.left, r.top, r.width, r.height]);
                                                                 } else { dioxus.send(null); }"
                                                            );
                                                            let Ok(Some(rect)) = ev.recv::<Option<[f64; 4]>>().await else {
                                                                return;
                                                            };
                                                            let pt = client_pct_from_rect(cx, cy, rect);
                                                            (pt, pt)
                                                        };

                                                        let (bx, by, bw, bh) = compute_drag_box(start_pt, end_pt, mk_w(), mk_h());

                                                        match active_tool {
                                                            CanvasTool::Measure => {
                                                                let dragged = (end_pt.0 - start_pt.0).abs() >= 1.5 || (end_pt.1 - start_pt.1).abs() >= 1.5;
                                                                let pair = if dragged {
                                                                    Some((start_pt, end_pt))
                                                                } else if let Some(m0) = measure_start() {
                                                                    measure_start.set(None);
                                                                    Some((m0, end_pt))
                                                                } else {
                                                                    measure_start.set(Some(end_pt));
                                                                    None
                                                                };
                                                                if let Some(((x1, y1), (x2, y2))) = pair {
                                                                    let dx_pt = ((x2 - x1) / 100.0) * pw_pt;
                                                                    let dy_pt = ((y2 - y1) / 100.0) * ph_pt;
                                                                    let dist_pt = (dx_pt * dx_pt + dy_pt * dy_pt).sqrt();
                                                                    let dist_in = dist_pt / 72.0;
                                                                    let dist_mm = dist_in * 25.4;
                                                                    measurements.with_mut(|list| {
                                                                        list.push(MeasureEntry {
                                                                            page: cur_pg,
                                                                            x1_pct: x1,
                                                                            y1_pct: y1,
                                                                            x2_pct: x2,
                                                                            y2_pct: y2,
                                                                            dist_pt,
                                                                            dist_mm,
                                                                            dist_in,
                                                                        });
                                                                    });
                                                                    toast.success(format!("Measured: {dist_mm:.1} mm ({dist_in:.2} in)"));
                                                                }
                                                            }
                                                            CanvasTool::Text => {
                                                                let txt = mk_text();
                                                                if txt.trim().is_empty() {
                                                                    toast.error("Enter text above the canvas before clicking the page.");
                                                                    return;
                                                                }
                                                                busy.set(true);
                                                                let _ = pwd;
                                                                match api.pdf_annotate_text(
                                                                    &fname,
                                                                    bytes,
                                                                    cur_pg,
                                                                    &txt,
                                                                    bx,
                                                                    by,
                                                                    inline_font_size(),
                                                                    &mk_color(),
                                                                    inline_whiteout(),
                                                                    &outn,
                                                                ).await {
                                                                    Ok(res) if res.success => {
                                                                        let out = res.filename.unwrap_or_default();
                                                                        sync_out(out.clone());
                                                                        toast.success(format!("Inserted text on P{cur_pg} → {out}"));
                                                                    }
                                                                    Ok(res) => toast.error(res.error.unwrap_or_else(|| "Text edit failed".to_string())),
                                                                    Err(err) => toast.error(err),
                                                                }
                                                                busy.set(false);
                                                            }
                                                            CanvasTool::Highlight | CanvasTool::Redact | CanvasTool::Comment | CanvasTool::Stamp => {
                                                                let kind_str = match active_tool {
                                                                    CanvasTool::Redact => "redact",
                                                                    CanvasTool::Comment => "comment",
                                                                    CanvasTool::Stamp => "stamp",
                                                                    _ => "highlight",
                                                                };
                                                                markup_items.with_mut(|list| {
                                                                    list.push(PdfMarkupItem {
                                                                        kind: kind_str.to_string(),
                                                                        page: cur_pg,
                                                                        x_pct: bx,
                                                                        y_pct: by,
                                                                        w_pct: bw,
                                                                        h_pct: bh,
                                                                        text: mk_text(),
                                                                        color: mk_color(),
                                                                    });
                                                                });
                                                                toast.info(format!("Placed {kind_str} ({bw:.0}% × {bh:.0}%) on P{cur_pg}. Click Apply in top bar."));
                                                            }
                                                            CanvasTool::Select => {}
                                                        }
                                                    });
                                                }
                                            },
                                            img {
                                                class: "acrobat-page-img",
                                                draggable: "false",
                                                src: "{page_image}",
                                                alt: "Page {active_pg}",
                                            }
                                            if let (Some(st), Some(cur)) = (canvas_drag_start(), canvas_drag_cur()) {
                                                {
                                                    let (mx, my, mw, mh) = marquee_rect(st, cur);
                                                    rsx! {
                                                        div {
                                                            class: "acrobat-drag-marquee",
                                                            style: "left: {mx}%; top: {my}%; width: {mw}%; height: {mh}%;",
                                                            span { "{mw:.0}% × {mh:.0}%" }
                                                        }
                                                    }
                                                }
                                            }
                                            // Search hit highlights on active page
                                            for (hi, hit) in search_hits.read().iter().filter(|m| m.page == active_pg).enumerate() {
                                                div {
                                                    key: "sh-{hi}",
                                                    class: "acrobat-overlay-hit",
                                                    style: "left: {hit.x_pct}%; top: {hit.y_pct}%; width: {hit.w_pct}%; height: {hit.h_pct}%;",
                                                }
                                            }
                                            // Queued markup overlays on active page
                                            for (mi, item) in markup_items.read().iter().filter(|m| m.page == active_pg).enumerate() {
                                                div {
                                                    key: "mkov-{mi}",
                                                    class: if item.kind == "redact" { "acrobat-overlay-markup is-redact" } else { "acrobat-overlay-markup" },
                                                    style: "left: {item.x_pct}%; top: {item.y_pct}%; width: {item.w_pct}%; height: {item.h_pct}%; background: {item.color};",
                                                    if item.kind == "comment" || item.kind == "stamp" {
                                                        span { "{item.text}" }
                                                    } else if item.kind == "redact" {
                                                        span { "REDACT" }
                                                    }
                                                }
                                            }
                                            // 2D Measurement vectors on active page
                                            if measurements.read().iter().any(|m| m.page == active_pg) || measure_start().is_some() {
                                                svg {
                                                    class: "acrobat-overlay-measure-svg",
                                                    view_box: "0 0 100 100",
                                                    preserve_aspect_ratio: "none",
                                                    for (msi, m) in measurements.read().iter().filter(|m| m.page == active_pg).enumerate() {
                                                        g { key: "ms-{msi}",
                                                            line { x1: "{m.x1_pct}", y1: "{m.y1_pct}", x2: "{m.x2_pct}", y2: "{m.y2_pct}", class: "acrobat-measure-line" }
                                                            circle { cx: "{m.x1_pct}", cy: "{m.y1_pct}", r: "0.7", class: "acrobat-measure-dot" }
                                                            circle { cx: "{m.x2_pct}", cy: "{m.y2_pct}", r: "0.7", class: "acrobat-measure-dot" }
                                                        }
                                                    }
                                                    if let Some((sx, sy)) = measure_start() {
                                                        circle { cx: "{sx}", cy: "{sy}", r: "0.9", class: "acrobat-measure-dot" }
                                                    }
                                                }
                                            }
                                        }
                                        if read_layout() == ReadLayout::TwoUp && active_pg < card_len {
                                            div {
                                                class: "acrobat-page-sheet",
                                                style: format!("max-width: 47%; width: 47%; flex-shrink: 0; cursor: pointer; transform: rotate({}deg);", canvas_rotate()),
                                                title: "Click to focus page {active_pg + 1}",
                                                onclick: {
                                                    let render_fn = render_active_page.clone();
                                                    move |_| {
                                                        let nxt = (active_pg + 1).min(card_len.max(1));
                                                        current_page.set(nxt);
                                                        render_fn(nxt, canvas_zoom());
                                                    }
                                                },
                                                if !companion_page_image.read().is_empty() {
                                                    img { class: "acrobat-page-img", src: "{companion_page_image}", alt: "PDF Page {active_pg + 1}" }
                                                } else if let Some(th) = thumbs.read().get(&(active_pg + 1)).cloned() {
                                                    img { class: "acrobat-page-img", src: "{th}", alt: "PDF Page {active_pg + 1}" }
                                                } else {
                                                    div { class: "acrobat-loading-card", "Loading page {active_pg + 1}…" }
                                                }
                                            }
                                        }
                                        if read_layout() == ReadLayout::Continuous {
                                            for pg_i in 1..=card_len.max(1) {
                                                if pg_i != active_pg {
                                                    {
                                                        let tsrc = continuous_pages
                                                            .read()
                                                            .get(&pg_i)
                                                            .cloned()
                                                            .or_else(|| thumbs.read().get(&pg_i).cloned());
                                                        let render_fn = render_active_page.clone();
                                                        rsx! {
                                                            div {
                                                                key: "cont-{pg_i}",
                                                                class: "acrobat-page-sheet",
                                                                style: format!(
                                                                    "{} cursor: pointer; opacity: 0.92; transform: rotate({}deg);",
                                                                    if canvas_fit_width() { "max-width: 780px; width: 94%;".to_string() } else { format!("width: {:.0}px;", (active_pg_dims.0 * canvas_zoom()).clamp(320.0, 1450.0)) },
                                                                    canvas_rotate()
                                                                ),
                                                                title: "Click to edit page {pg_i}",
                                                                onclick: move |_| {
                                                                    current_page.set(pg_i);
                                                                    render_fn(pg_i, canvas_zoom());
                                                                },
                                                                if let Some(src) = tsrc {
                                                                    img { class: "acrobat-page-img", src: "{src}", alt: "PDF Page {pg_i}" }
                                                                } else {
                                                                    div { class: "acrobat-loading-card", "Page {pg_i}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        div { class: "acrobat-loading-card", "Preparing canvas… Use 'Reader' or 'Organize pages' if PyMuPDF is initializing." }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Cards {
                            div { class: "pdfcraft-cards-stage",
                                div { class: "pdfcraft-cards-grid",
                                    for (i, card) in cards.read().clone().into_iter().enumerate() {
                                        {
                                            let is_sel = selected_idx() == i;
                                            let rot = card.rotate;
                                            let thumb_url = thumbs.read().get(&card.source_page).cloned();
                                            let snippet = if card.preview.is_empty() {
                                                "Graphical / scanned page".to_string()
                                            } else {
                                                card.preview.clone()
                                            };
                                            rsx! {
                                                div {
                                                    key: "card-{card.uid}",
                                                    class: if is_sel { "pdfcraft-page-card selected" } else { "pdfcraft-page-card" },
                                                    onclick: {
                                                        let render_fn = render_active_page.clone();
                                                        move |_| {
                                                            selected_idx.set(i);
                                                            current_page.set(i + 1);
                                                            render_fn(i + 1, canvas_zoom());
                                                        }
                                                    },
                                                    div { class: "pdfcraft-card-head",
                                                        span { class: "pdfcraft-page-num", "Page {i + 1}" }
                                                        span { class: "pdf-row-meta", "src #{card.source_page}" }
                                                    }
                                                    div { class: "pdfcraft-card-sheet",
                                                        if let Some(timg) = thumb_url {
                                                            img {
                                                                class: "pdfcraft-card-thumb-img",
                                                                src: "{timg}",
                                                                style: "transform: rotate({rot}deg);",
                                                                alt: "Page {i + 1}",
                                                            }
                                                        } else {
                                                            div {
                                                                class: "pdfcraft-sheet-preview",
                                                                style: "transform: rotate({rot}deg);",
                                                                p { "{snippet}" }
                                                            }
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
                                                                    push_undo(undo_stack, redo_stack, format!("Move p.{} earlier", i + 1), cur.clone());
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
                                                                    push_undo(undo_stack, redo_stack, format!("Move p.{} later", i + 1), cur.clone());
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
                                                                push_undo(undo_stack, redo_stack, format!("Rotate p.{}", i + 1), cur.clone());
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
                                                                push_undo(undo_stack, redo_stack, format!("Duplicate p.{}", i + 1), cur.clone());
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
                                                                    push_undo(undo_stack, redo_stack, format!("Remove p.{}", i + 1), cur.clone());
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
                            }
                        } else if view() == WorkbenchView::SignText {
                            div { class: "acrobat-panel-scroll",
                                SignAnnotatePanel {
                                    external_pdf: active_ext_pdf.clone(),
                                    external_pages: Some(card_len.max(1)),
                                    initial_mode: Some(sign_initial_mode()),
                                    on_complete: sync_saved_output.clone(),
                                }
                            }
                        } else if view() == WorkbenchView::Organize {
                            div { class: "acrobat-panel-scroll",
                                OrganizePageNumPanel {
                                    external_pdf: active_ext_pdf.clone(),
                                    external_pages: Some(card_len.max(1)),
                                    on_complete: sync_saved_output.clone(),
                                }
                            }
                        } else if view() == WorkbenchView::Ocr {
                            div { class: "acrobat-panel-scroll",
                                OcrPanel {
                                    external_pdf: active_ext_pdf.clone(),
                                    on_complete: sync_saved_output.clone(),
                                }
                            }
                        } else if view() == WorkbenchView::Reader {
                            div {
                                class: if reader_fullscreen() { "pdfcraft-reader-shell is-fullscreen" } else { "pdfcraft-reader-shell" },
                                tabindex: "0",
                                onmounted: move |e| {
                                    spawn(async move {
                                        let _ = e.set_focus(true).await;
                                    });
                                },
                                onkeydown: {
                                    let go = reader_go.clone();
                                    let close = reader_close.clone();
                                    move |e: KeyboardEvent| {
                                        if e.key() == Key::Escape {
                                            e.stop_propagation();
                                            if reader_fullscreen() {
                                                reader_fullscreen.set(false);
                                            } else {
                                                close.call(());
                                            }
                                        } else if e.key() == Key::ArrowLeft {
                                            e.stop_propagation();
                                            go.call(reader_pg.saturating_sub(1).max(1));
                                        } else if e.key() == Key::ArrowRight {
                                            e.stop_propagation();
                                            go.call((reader_pg + 1).min(reader_page_count));
                                        }
                                    }
                                },
                                div { class: "pdfcraft-reader-bar",
                                    div { class: "pdfcraft-reader-title",
                                        Icon { kind: IconKind::File, size: 15 }
                                        span { class: "pdfcraft-reader-name", title: "{pdf_name}", "{pdf_name}" }
                                        span { class: "pdfcraft-reader-badge", "PDF Reader" }
                                    }
                                    div { class: "pdfcraft-reader-controls",
                                        button {
                                            class: "pdfcraft-reader-btn",
                                            r#type: "button",
                                            title: "Previous page (Left arrow)",
                                            aria_label: "Previous page",
                                            disabled: page_rendering() || reader_pg <= 1,
                                            onclick: {
                                                let go = reader_go.clone();
                                                move |_| go.call(reader_pg.saturating_sub(1).max(1))
                                            },
                                            Icon { kind: IconKind::ChevronLeft, size: 16 }
                                        }
                                        span { class: "pdfcraft-reader-count", "Page {reader_pg} / {reader_page_count}" }
                                        button {
                                            class: "pdfcraft-reader-btn",
                                            r#type: "button",
                                            title: "Next page (Right arrow)",
                                            aria_label: "Next page",
                                            disabled: page_rendering() || reader_pg >= reader_page_count,
                                            onclick: {
                                                let go = reader_go.clone();
                                                move |_| go.call((reader_pg + 1).min(reader_page_count))
                                            },
                                            Icon { kind: IconKind::ChevronRight, size: 16 }
                                        }
                                        span { class: "pdfcraft-reader-divider" }
                                        button {
                                            class: "pdfcraft-reader-btn",
                                            r#type: "button",
                                            title: "Zoom out",
                                            aria_label: "Zoom out",
                                            disabled: reader_zoom() <= 0.75 || page_rendering(),
                                            onclick: {
                                                let zb = reader_zoom_by.clone();
                                                move |_| zb.call(-0.25)
                                            },
                                            Icon { kind: IconKind::ZoomOut, size: 15 }
                                        }
                                        span { class: "pdfcraft-reader-zoom", "{reader_zoom_pct}%" }
                                        button {
                                            class: "pdfcraft-reader-btn",
                                            r#type: "button",
                                            title: "Zoom in",
                                            aria_label: "Zoom in",
                                            disabled: reader_zoom() >= 3.0 || page_rendering(),
                                            onclick: {
                                                let zb = reader_zoom_by.clone();
                                                move |_| zb.call(0.25)
                                            },
                                            Icon { kind: IconKind::ZoomIn, size: 15 }
                                        }
                                        button {
                                            class: "pdfcraft-reader-btn is-text",
                                            r#type: "button",
                                            title: "Fit page to width",
                                            disabled: page_rendering(),
                                            onclick: {
                                                let go = reader_go.clone();
                                                move |_| {
                                                    reader_zoom.set(1.0);
                                                    go.call(reader_pg);
                                                }
                                            },
                                            "Fit"
                                        }
                                        button {
                                            class: "pdfcraft-reader-btn is-accent",
                                            r#type: "button",
                                            title: if reader_fullscreen() { "Exit fullscreen" } else { "Enter fullscreen" },
                                            aria_label: if reader_fullscreen() { "Exit fullscreen" } else { "Enter fullscreen" },
                                            onclick: move |_| reader_fullscreen.set(!reader_fullscreen()),
                                            Icon {
                                                kind: if reader_fullscreen() { IconKind::Minimize } else { IconKind::Maximize },
                                                size: 15
                                            }
                                        }
                                        button {
                                            class: "pdfcraft-reader-btn",
                                            r#type: "button",
                                            title: "Close reader",
                                            aria_label: "Close reader",
                                            onclick: {
                                                let close = reader_close.clone();
                                                move |_| close.call(())
                                            },
                                            Icon { kind: IconKind::Close, size: 16 }
                                        }
                                    }
                                }
                                div { class: "pdfcraft-reader-stage",
                                    if page_rendering() && page_image.read().is_empty() {
                                        div { class: "pdfcraft-reader-loading", "Rendering page {reader_pg}." }
                                    } else if !page_image.read().is_empty() {
                                        img {
                                            class: "pdfcraft-reader-page",
                                            src: "{page_image}",
                                            alt: "Page {reader_pg}",
                                            draggable: "false",
                                            style: "width: {reader_page_px:.0}px;",
                                        }
                                    } else {
                                        div { class: "pdfcraft-reader-loading", "No page preview available." }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Security {
                            div { class: "acrobat-panel-scroll",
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
                                            let sync_out = sync_saved_output.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let sync_out = sync_out.clone();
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
                                                            sync_out(out.clone());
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
                            }
                        } else if view() == WorkbenchView::Compress {
                            div { class: "acrobat-panel-scroll",
                                div { class: "pdf-subcard",
                                    h3 { "Compress & Sanitize PDF (PyMuPDF Deflate + Garbage Collection)" }
                                    p { class: "status-text",
                                        "Rewrites the object graph, deduplicates streams, strips dead indirect objects, and applies lossless deflate compression offline."
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Output Filename" }
                                        input { class: "input", value: "{output_name}", oninput: move |e| output_name.set(e.value()) }
                                    }
                                    button {
                                        class: "button primary sm",
                                        disabled: busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let sync_out = sync_saved_output.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let sync_out = sync_out.clone();
                                                let fname = pdf_name();
                                                let bytes = pdf_bytes.read().clone();
                                                let pwd = password();
                                                let outn = output_name();
                                                busy.set(true);
                                                spawn(async move {
                                                    match api.pdf_compress(&fname, bytes, &pwd, &outn, "balanced", None).await {
                                                        Ok(res) if res.success => {
                                                            let out = res.filename.unwrap_or_default();
                                                            let orig = res.original_bytes.unwrap_or(0);
                                                            let comp = res.compressed_bytes.unwrap_or(0);
                                                            compress_stats.set(Some((orig, comp, out.clone())));
                                                            sync_out(out.clone());
                                                            toast.success(format!("Compressed PDF saved: {out}"));
                                                        }
                                                        Ok(res) => toast.error(res.error.unwrap_or_else(|| "Compress failed".to_string())),
                                                        Err(e) => toast.error(e),
                                                    }
                                                    busy.set(false);
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Archive, size: 14 }
                                        span { if busy() { "Optimizing…" } else { "Compress & Rewrite PDF" } }
                                    }
                                    if let Some((orig, comp, ref fname)) = *compress_stats.read() {
                                        div { class: "acrobat-compress-report",
                                            strong { "Optimization Complete: {fname}" }
                                            p { "Original: {orig / 1024} KB → Optimized: {comp / 1024} KB" }
                                        }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Compare {
                            div { class: "acrobat-panel-scroll",
                                div { class: "pdf-subcard",
                                    div { class: "acrobat-panel-head-row",
                                        div {
                                            h3 { "Compare Two PDF Files" }
                                            p { class: "status-text",
                                                "Side-by-side visual page comparison & line-level text diff against the active PDF ({pdf_name()})."
                                            }
                                        }
                                        div { class: "pdf-inline-row",
                                            label { class: "button secondary sm", r#for: "acrobat-compare-input",
                                                Icon { kind: IconKind::Upload, size: 14 }
                                                span { if cmp_other_name().is_empty() { "Choose Second PDF" } else { "{cmp_other_name()}" } }
                                            }
                                            input {
                                                id: "acrobat-compare-input",
                                                class: "sr-only",
                                                r#type: "file",
                                                accept: ".pdf",
                                                onchange: move |e| {
                                                    if let Some(f) = e.files().into_iter().next() {
                                                        let n = f.name();
                                                        cmp_result.set(None);
                                                        spawn(async move {
                                                            if let Ok(b) = f.read_bytes().await {
                                                                cmp_other_name.set(n);
                                                                cmp_other_bytes.set(b.to_vec());
                                                            }
                                                        });
                                                    }
                                                },
                                            }
                                            button {
                                                class: "button primary sm",
                                                disabled: busy() || cmp_other_bytes.read().is_empty(),
                                                onclick: {
                                                    let api = api.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let na = pdf_name();
                                                        let ba = pdf_bytes.read().clone();
                                                        let nb = cmp_other_name();
                                                        let bb = cmp_other_bytes.read().clone();
                                                        let pa = password();
                                                        busy.set(true);
                                                        spawn(async move {
                                                            match api.pdf_compare(&na, ba, &nb, bb, &pa, "").await {
                                                                Ok(res) if res.success => {
                                                                    cmp_page_idx.set(0);
                                                                    toast.success(format!("Compared: {} changed / {} identical page(s)", res.changed_pages, res.identical_pages));
                                                                    cmp_result.set(Some(res));
                                                                }
                                                                Ok(res) => toast.error(res.error.unwrap_or_else(|| "Compare failed".to_string())),
                                                                Err(e) => toast.error(e),
                                                            }
                                                            busy.set(false);
                                                        });
                                                    }
                                                },
                                                Icon { kind: IconKind::Convert, size: 14 }
                                                span { if busy() { "Comparing…" } else { "Run Compare" } }
                                            }
                                        }
                                    }

                                    if let Some(ref cres) = *cmp_result.read() {
                                        div { class: "acrobat-compare-summary",
                                            span { class: "format-chip", "{cres.left_name} ({cres.left_pages}p)" }
                                            span { class: "format-chip", "vs {cres.right_name} ({cres.right_pages}p)" }
                                            span { class: "format-chip status-warn", "{cres.changed_pages} Changed" }
                                            span { class: "format-chip status-ok", "{cres.identical_pages} Identical" }
                                        }
                                        if !cres.pages.is_empty() {
                                            div { class: "acrobat-compare-tabs",
                                                for (pi, p) in cres.pages.iter().enumerate() {
                                                    button {
                                                        key: "cmpp-{p.page}",
                                                        class: if cmp_page_idx() == pi { "tutorial-pill-link active" } else { "tutorial-pill-link" },
                                                        onclick: move |_| cmp_page_idx.set(pi),
                                                        "Page {p.page} "
                                                        if p.identical { "(Match)" } else { "(Δ +{p.added}/-{p.removed})" }
                                                    }
                                                }
                                            }
                                            if let Some(pg) = cres.pages.get(cmp_page_idx()) {
                                                div { class: "acrobat-compare-grid",
                                                    div { class: "acrobat-compare-pane",
                                                        div { class: "acrobat-compare-pane-head", "A: {cres.left_name} · P{pg.page}" }
                                                        if !pg.left_image.is_empty() {
                                                            img { class: "acrobat-compare-img", src: "{pg.left_image}", alt: "Left P{pg.page}" }
                                                        } else {
                                                            p { class: "status-text", "No page {pg.page} in left document." }
                                                        }
                                                    }
                                                    div { class: "acrobat-compare-pane",
                                                        div { class: "acrobat-compare-pane-head", "B: {cres.right_name} · P{pg.page}" }
                                                        if !pg.right_image.is_empty() {
                                                            img { class: "acrobat-compare-img", src: "{pg.right_image}", alt: "Right P{pg.page}" }
                                                        } else {
                                                            p { class: "status-text", "No page {pg.page} in right document." }
                                                        }
                                                    }
                                                }
                                                div { class: "acrobat-diff-box",
                                                    if pg.diff_lines.is_empty() {
                                                        span { class: "status-text",
                                                            if pg.identical { "Pages match identically." } else { "Visual rendering differs cleanly (graphical / pixel difference)." }
                                                        }
                                                    } else {
                                                        for (di, ln) in pg.diff_lines.iter().enumerate() {
                                                            div {
                                                                key: "dl-{di}",
                                                                class: if ln.starts_with('+') { "acrobat-diff-line is-add" } else if ln.starts_with('-') { "acrobat-diff-line is-del" } else { "acrobat-diff-line" },
                                                                "{ln}"
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Forms {
                            div { class: "acrobat-panel-scroll",
                                div { class: "pdf-sign-workbench",
                                    div { class: "pdf-sign-controls",
                                        div { class: "acrobat-panel-head-row",
                                            h3 { "Prepare & Fill Forms (AcroForm)" }
                                            button {
                                                class: "button secondary sm",
                                                disabled: forms_loading(),
                                                onclick: {
                                                    let load_forms_btn = load_forms.clone();
                                                    move |_| load_forms_btn()
                                                },
                                                Icon { kind: IconKind::Refresh, size: 13 }
                                                span { "Scan Fields" }
                                            }
                                        }

                                        // Section A: Fill Existing Form Widgets
                                        h4 { class: "acrobat-subhead", "Existing Fields ({form_fields.read().len()})" }
                                        if form_fields.read().is_empty() {
                                            p { class: "status-text", "No interactive AcroForm fields detected yet. Click the page preview on the right to add text or checkbox fields." }
                                        } else {
                                            div { class: "acrobat-forms-list",
                                                for (fi, fld) in form_fields.read().clone().into_iter().enumerate() {
                                                    {
                                                        let key_name = fld.name.clone();
                                                        let cur_val = fill_map.read().get(&key_name).cloned().unwrap_or_else(|| fld.value.clone());
                                                        let is_chk = fld.field_type == "checkbox";
                                                        rsx! {
                                                            div { key: "ff-{fi}", class: "acrobat-form-row",
                                                                span { class: "format-chip", "P{fld.page} · {fld.field_type}" }
                                                                strong { class: "acrobat-form-label", "{key_name}" }
                                                                if is_chk {
                                                                    input {
                                                                        r#type: "checkbox",
                                                                        checked: matches!(cur_val.to_lowercase().as_str(), "true" | "1" | "yes" | "on"),
                                                                        onchange: move |e| {
                                                                            let mut m = fill_map.read().clone();
                                                                            m.insert(key_name.clone(), if e.checked() { "true".to_string() } else { "false".to_string() });
                                                                            fill_map.set(m);
                                                                        },
                                                                    }
                                                                } else {
                                                                    input {
                                                                        class: "input xs",
                                                                        value: "{cur_val}",
                                                                        oninput: move |e| {
                                                                            let mut m = fill_map.read().clone();
                                                                            m.insert(key_name.clone(), e.value());
                                                                            fill_map.set(m);
                                                                        },
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        // Section B: Author New AcroForm Field
                                        h4 { class: "acrobat-subhead", "Add New Form Field (Click Page Preview to Place)" }
                                        div { class: "pdf-inline-grid",
                                            div { class: "pdf-field",
                                                label { class: "label", "Field Name" }
                                                input { class: "input xs", value: "{new_f_name}", oninput: move |e| new_f_name.set(e.value()) }
                                            }
                                            div { class: "pdf-field",
                                                label { class: "label", "Type" }
                                                select {
                                                    class: "input xs",
                                                    value: "{new_f_kind}",
                                                    onchange: move |e| new_f_kind.set(e.value()),
                                                    option { value: "text", "Text Box" }
                                                    option { value: "checkbox", "Checkbox" }
                                                }
                                            }
                                            div { class: "pdf-field",
                                                label { class: "label", "Default Value" }
                                                input { class: "input xs", value: "{new_f_val}", placeholder: "Optional", oninput: move |e| new_f_val.set(e.value()) }
                                            }
                                        }
                                        div { class: "pdf-inline-row",
                                            span { class: "acrobat-hint-txt", "Target: P{active_pg} · X={new_f_x():.1}% Y={new_f_y():.1}% ({new_f_w():.0}% × {new_f_h():.0}%)" }
                                            button {
                                                class: "button secondary sm",
                                                onclick: move |_| {
                                                    let kind = new_f_kind();
                                                    let w = new_f_w();
                                                    let h = new_f_h();
                                                    new_fields.with_mut(|list| {
                                                        list.push(PdfNewFormField {
                                                            name: new_f_name(),
                                                            kind,
                                                            page: active_pg,
                                                            x_pct: new_f_x(),
                                                            y_pct: new_f_y(),
                                                            w_pct: w,
                                                            h_pct: h,
                                                            value: new_f_val(),
                                                        });
                                                    });
                                                    toast.info(format!("Staged new form field on P{active_pg}"));
                                                },
                                                Icon { kind: IconKind::Plus, size: 13 }
                                                span { "Stage Field ({new_fields.read().len()})" }
                                            }
                                        }

                                        div { class: "pdf-inline-row",
                                            label { class: "pdf-toggle-check",
                                                input { r#type: "checkbox", checked: form_flatten(), onchange: move |e| form_flatten.set(e.checked()) }
                                                span { "Flatten fields into static PDF" }
                                            }
                                            button {
                                                class: "button primary sm",
                                                disabled: busy() || (form_fields.read().is_empty() && new_fields.read().is_empty() && !form_flatten()),
                                                onclick: {
                                                    let api = api.clone();
                                                    let sync_out = sync_saved_output.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let sync_out = sync_out.clone();
                                                        let fname = pdf_name();
                                                        let bytes = pdf_bytes.read().clone();
                                                        let fv = fill_map.read().clone();
                                                        let nf = new_fields.read().clone();
                                                        let flt = form_flatten();
                                                        let pwd = password();
                                                        let outn = output_name();
                                                        busy.set(true);
                                                        spawn(async move {
                                                            match api.pdf_forms_apply(&fname, bytes, &fv, &nf, flt, &pwd, &outn).await {
                                                                Ok(res) if res.success => {
                                                                    let out = res.filename.unwrap_or_default();
                                                                    new_fields.set(Vec::new());
                                                                    sync_out(out.clone());
                                                                    toast.success(format!("Saved PDF form: {out}"));
                                                                }
                                                                Ok(res) => toast.error(res.error.unwrap_or_else(|| "Form save failed".to_string())),
                                                                Err(e) => toast.error(e),
                                                            }
                                                            busy.set(false);
                                                        });
                                                    }
                                                },
                                                Icon { kind: IconKind::Save, size: 14 }
                                                span { if busy() { "Saving Form…" } else { "Save Form PDF" } }
                                            }
                                        }
                                    }

                                    // Interactive Form Placement Sheet Preview (Click or Drag to Resize)
                                    div { class: "pdf-preview-col",
                                        label { class: "label", "Page {active_pg} Placement (Click or Drag Box)" }
                                        div {
                                            id: "acrobat-form-sheet",
                                            class: "acrobat-form-sheet",
                                            onmousedown: move |e: MouseEvent| {
                                                let cx = e.client_coordinates().x;
                                                let cy = e.client_coordinates().y;
                                                form_drag_active.set(true);
                                                form_drag_rect.set(None);
                                                form_drag_start.set(None);
                                                form_drag_cur.set(None);
                                                spawn(async move {
                                                    let mut ev = document::eval(
                                                        "const r = document.getElementById('acrobat-form-sheet')?.getBoundingClientRect();
                                                         if (r && r.width > 0 && r.height > 0) {
                                                             dioxus.send([r.left, r.top, r.width, r.height]);
                                                         } else { dioxus.send(null); }"
                                                    );
                                                    if let Ok(Some(rect)) = ev.recv::<Option<[f64; 4]>>().await {
                                                        if form_drag_active() {
                                                            let pt = client_pct_from_rect(cx, cy, rect);
                                                            form_drag_rect.set(Some(rect));
                                                            form_drag_start.set(Some(pt));
                                                            form_drag_cur.set(Some(pt));
                                                        }
                                                    }
                                                });
                                            },
                                            onmousemove: move |e: MouseEvent| {
                                                if !form_drag_active() {
                                                    return;
                                                }
                                                if let Some(rect) = form_drag_rect() {
                                                    form_drag_cur.set(Some(client_pct_from_rect(
                                                        e.client_coordinates().x,
                                                        e.client_coordinates().y,
                                                        rect,
                                                    )));
                                                }
                                            },
                                            onmouseup: move |e: MouseEvent| {
                                                let cx = e.client_coordinates().x;
                                                let cy = e.client_coordinates().y;
                                                let rect_opt = form_drag_rect();
                                                let start_opt = form_drag_start();
                                                form_drag_active.set(false);
                                                form_drag_rect.set(None);
                                                form_drag_start.set(None);
                                                form_drag_cur.set(None);
                                                let def_w = if new_f_kind() == "checkbox" { 4.0 } else { 28.0 };
                                                let def_h = if new_f_kind() == "checkbox" { 3.2 } else { 4.5 };

                                                spawn(async move {
                                                    let (st, end) = if let (Some(rect), Some(st)) = (rect_opt, start_opt) {
                                                        (st, client_pct_from_rect(cx, cy, rect))
                                                    } else {
                                                        let mut ev = document::eval(
                                                            "const r = document.getElementById('acrobat-form-sheet')?.getBoundingClientRect();
                                                             if (r && r.width > 0 && r.height > 0) {
                                                                 dioxus.send([r.left, r.top, r.width, r.height]);
                                                             } else { dioxus.send(null); }"
                                                        );
                                                        let Ok(Some(rect)) = ev.recv::<Option<[f64; 4]>>().await else {
                                                            return;
                                                        };
                                                        let pt = client_pct_from_rect(cx, cy, rect);
                                                        (pt, pt)
                                                    };
                                                    let (fx, fy, fw, fh) = compute_drag_box(st, end, def_w, def_h);
                                                    new_f_x.set(fx);
                                                    new_f_y.set(fy);
                                                    new_f_w.set(fw);
                                                    new_f_h.set(fh);
                                                });
                                            },
                                            if !page_image.read().is_empty() {
                                                img { class: "acrobat-page-img", draggable: "false", src: "{page_image}", alt: "Form Page {active_pg}" }
                                            } else {
                                                div { class: "pdf-sheet-lines",
                                                    for idx in 0..10 { div { key: "fl-{idx}", class: "pdf-sheet-line" } }
                                                }
                                            }
                                            if let (Some(st), Some(cur)) = (form_drag_start(), form_drag_cur()) {
                                                {
                                                    let (mx, my, mw, mh) = marquee_rect(st, cur);
                                                    rsx! {
                                                        div {
                                                            class: "acrobat-drag-marquee",
                                                            style: "left: {mx}%; top: {my}%; width: {mw}%; height: {mh}%;",
                                                        }
                                                    }
                                                }
                                            }
                                            div {
                                                class: "acrobat-form-cursor",
                                                style: "left: {new_f_x()}%; top: {new_f_y()}%; width: {new_f_w()}%; height: {new_f_h()}%;",
                                                "{new_f_name}"
                                            }
                                        }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Certificates {
                            div { class: "acrobat-panel-scroll",
                                div { class: "pdf-subcard",
                                    div { class: "acrobat-panel-head-row",
                                        div {
                                            h3 { "Use a Certificate (PKCS#12 / X.509 Digital Signature)" }
                                            p { class: "status-text",
                                                "Embed a cryptographic PKCS#7 detached signature into the PDF using your own .pfx/.p12 file, or generate an instant local RSA-2048 X.509 certificate."
                                            }
                                        }
                                        button {
                                            class: "button secondary sm",
                                            onclick: {
                                                let load_s = load_sigs.clone();
                                                move |_| load_s()
                                            },
                                            Icon { kind: IconKind::Refresh, size: 13 }
                                            span { "Verify Signatures" }
                                        }
                                    }

                                    if !cert_sigs.read().is_empty() {
                                        div { class: "acrobat-forms-list",
                                            for (si, sig) in cert_sigs.read().iter().enumerate() {
                                                div { key: "sig-{si}", class: "pdfcraft-markup-row",
                                                    div { class: "pdfcraft-markup-meta",
                                                        span {
                                                            class: if sig.intact { "format-chip status-ok" } else { "format-chip status-warn" },
                                                            if sig.intact { "✓ Intact · {sig.signer}" } else { "⚠ Unverified · {sig.signer}" }
                                                        }
                                                        span { class: "pdfcraft-markup-txt", "{sig.field} · {sig.reason} ({sig.location})" }
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    div { class: "pdf-inline-grid",
                                        div { class: "pdf-field",
                                            label { class: "label", "Signer Name (CN)" }
                                            input { class: "input xs", value: "{cert_signer}", oninput: move |e| cert_signer.set(e.value()) }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Reason" }
                                            input { class: "input xs", value: "{cert_reason}", oninput: move |e| cert_reason.set(e.value()) }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "Location" }
                                            input { class: "input xs", value: "{cert_location}", oninput: move |e| cert_location.set(e.value()) }
                                        }
                                    }
                                    div { class: "pdf-inline-grid",
                                        div { class: "pdf-field",
                                            label { class: "label", "Optional .PFX / .P12 Certificate" }
                                            div { class: "pdf-inline-row",
                                                label { class: "button secondary sm", r#for: "acrobat-pfx-input",
                                                    Icon { kind: IconKind::Upload, size: 13 }
                                                    span { if cert_pfx_name().is_empty() { "Upload .pfx / .p12 (Optional)" } else { "{cert_pfx_name()}" } }
                                                }
                                                input {
                                                    id: "acrobat-pfx-input",
                                                    class: "sr-only",
                                                    r#type: "file",
                                                    accept: ".pfx,.p12",
                                                    onchange: move |e| {
                                                        if let Some(f) = e.files().into_iter().next() {
                                                            let n = f.name();
                                                            spawn(async move {
                                                                if let Ok(b) = f.read_bytes().await {
                                                                    cert_pfx_name.set(n);
                                                                    cert_pfx_bytes.set(Some(b.to_vec()));
                                                                }
                                                            });
                                                        }
                                                    },
                                                }
                                            }
                                        }
                                        div { class: "pdf-field",
                                            label { class: "label", "PFX Password (if required)" }
                                            input {
                                                class: "input xs",
                                                r#type: "password",
                                                placeholder: "Leave blank for self-signed local cert",
                                                value: "{cert_pfx_pwd}",
                                                oninput: move |e| cert_pfx_pwd.set(e.value()),
                                            }
                                        }
                                    }
                                    button {
                                        class: "button primary sm",
                                        disabled: busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let sync_out = sync_saved_output.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let sync_out = sync_out.clone();
                                                let fname = pdf_name();
                                                let bytes = pdf_bytes.read().clone();
                                                let pfx = cert_pfx_bytes().map(|b| (cert_pfx_name(), b));
                                                let ppwd = cert_pfx_pwd();
                                                let sn = cert_signer();
                                                let rsn = cert_reason();
                                                let loc = cert_location();
                                                let pg = active_pg;
                                                let pwd = password();
                                                let outn = output_name();
                                                busy.set(true);
                                                spawn(async move {
                                                    match api.pdf_cert_sign(&fname, bytes, pfx, &ppwd, &sn, &rsn, &loc, pg, &pwd, &outn).await {
                                                        Ok(res) if res.success => {
                                                            let out = res.filename.unwrap_or_default();
                                                            sync_out(out.clone());
                                                            toast.success(format!("Digitally signed PDF: {out}"));
                                                        }
                                                        Ok(res) => toast.error(res.error.unwrap_or_else(|| "Signing failed".to_string())),
                                                        Err(e) => toast.error(e),
                                                    }
                                                    busy.set(false);
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Lock, size: 14 }
                                        span { if busy() { "Signing…" } else { "Sign PDF with Certificate" } }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Standards {
                            div { class: "acrobat-panel-scroll",
                                div { class: "pdf-subcard",
                                    h3 { "Apply PDF Standards (PDF/A Archival Audit & Sanitizer)" }
                                    p { class: "status-text",
                                        "Audit encryption, embedded scripts, attachments, and metadata, then sanitize and embed PDF/A-1b XMP metadata."
                                    }
                                    div { class: "pdf-inline-row",
                                        button {
                                            class: "button secondary sm",
                                            disabled: busy(),
                                            onclick: {
                                                let api = api.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let fname = pdf_name();
                                                    let bytes = pdf_bytes.read().clone();
                                                    let pwd = password();
                                                    let outn = output_name();
                                                    busy.set(true);
                                                    spawn(async move {
                                                        match api.pdf_standards(&fname, bytes, false, &pwd, &outn).await {
                                                            Ok(res) if res.success => standards_report.set(Some(res)),
                                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "Audit failed".to_string())),
                                                            Err(e) => toast.error(e),
                                                        }
                                                        busy.set(false);
                                                    });
                                                }
                                            },
                                            Icon { kind: IconKind::Search, size: 14 }
                                            span { "Run PDF/A Audit" }
                                        }
                                        button {
                                            class: "button primary sm",
                                            disabled: busy(),
                                            onclick: {
                                                let api = api.clone();
                                                let sync_out = sync_saved_output.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let sync_out = sync_out.clone();
                                                    let fname = pdf_name();
                                                    let bytes = pdf_bytes.read().clone();
                                                    let pwd = password();
                                                    let outn = output_name();
                                                    busy.set(true);
                                                    spawn(async move {
                                                        match api.pdf_standards(&fname, bytes, true, &pwd, &outn).await {
                                                            Ok(res) if res.success => {
                                                                let out = res.filename.clone().unwrap_or_default();
                                                                standards_report.set(Some(res));
                                                                if !out.is_empty() {
                                                                    sync_out(out.clone());
                                                                    toast.success(format!("Saved PDF/A-1b sanitized PDF: {out}"));
                                                                }
                                                            }
                                                            Ok(res) => toast.error(res.error.unwrap_or_else(|| "PDF/A conversion failed".to_string())),
                                                            Err(e) => toast.error(e),
                                                        }
                                                        busy.set(false);
                                                    });
                                                }
                                            },
                                            Icon { kind: IconKind::Check, size: 14 }
                                            span { if busy() { "Sanitizing…" } else { "Sanitize & Export PDF/A" } }
                                        }
                                    }

                                    if let Some(ref rep) = *standards_report.read() {
                                        div { class: "acrobat-standards-grid",
                                            for (lbl, ok) in [
                                                ("Unencrypted", rep.after.encryption_free),
                                                ("Script-Free (No JS)", rep.after.js_free),
                                                ("Attachment-Free", rep.after.attachments_free),
                                                ("Title Metadata", rep.after.has_title),
                                                ("PDF/A-1b XMP Packet", rep.after.has_xmp),
                                            ] {
                                                span {
                                                    key: "{lbl}",
                                                    class: if ok { "format-chip status-ok" } else { "format-chip status-warn" },
                                                    if ok { "✓ {lbl}" } else { "⚠ {lbl}" }
                                                }
                                            }
                                            span { class: "format-chip", "Fonts: {rep.after.fonts_detected}" }
                                        }
                                    }
                                }
                            }
                        } else if view() == WorkbenchView::Guided {
                            div { class: "acrobat-panel-scroll",
                                div { class: "pdf-subcard",
                                    h3 { "Use Guided Actions (One-Click PDF Pipeline)" }
                                    p { class: "status-text",
                                        "Chain repeatable studio actions into a single offline execution pass."
                                    }
                                    div { class: "acrobat-guided-list",
                                        label { class: "pdf-toggle-check",
                                            input { r#type: "checkbox", checked: pipe_stamp(), onchange: move |e| pipe_stamp.set(e.checked()) }
                                            span { "1. Stamp Top Badge" }
                                        }
                                        if pipe_stamp() {
                                            input { class: "input xs", value: "{pipe_stamp_txt}", oninput: move |e| pipe_stamp_txt.set(e.value()) }
                                        }
                                        label { class: "pdf-toggle-check",
                                            input { r#type: "checkbox", checked: pipe_numbers(), onchange: move |e| pipe_numbers.set(e.checked()) }
                                            span { "2. Add Footer Page Numbers (Page n of total)" }
                                        }
                                        label { class: "pdf-toggle-check",
                                            input { r#type: "checkbox", checked: pipe_standards(), onchange: move |e| pipe_standards.set(e.checked()) }
                                            span { "3. Apply PDF/A-1b Archival Cleanup" }
                                        }
                                        label { class: "pdf-toggle-check",
                                            input { r#type: "checkbox", checked: pipe_compress(), onchange: move |e| pipe_compress.set(e.checked()) }
                                            span { "4. Compress & Deduplicate Object Graph" }
                                        }
                                        label { class: "pdf-toggle-check",
                                            input { r#type: "checkbox", checked: pipe_encrypt(), onchange: move |e| pipe_encrypt.set(e.checked()) }
                                            span { "5. Encrypt Final PDF (AES-256)" }
                                        }
                                        if pipe_encrypt() {
                                            input {
                                                class: "input xs",
                                                r#type: "password",
                                                placeholder: "AES-256 password",
                                                value: "{pipe_pwd}",
                                                oninput: move |e| pipe_pwd.set(e.value()),
                                            }
                                        }
                                    }
                                    button {
                                        class: "button primary sm",
                                        disabled: busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let sync_out = sync_saved_output.clone();
                                            move |_| {
                                                let mut steps = Vec::new();
                                                if pipe_stamp() {
                                                    steps.push(serde_json::json!({ "op": "stamp", "text": pipe_stamp_txt() }));
                                                }
                                                if pipe_numbers() {
                                                    steps.push(serde_json::json!({ "op": "page_numbers" }));
                                                }
                                                if pipe_standards() {
                                                    steps.push(serde_json::json!({ "op": "standards" }));
                                                }
                                                if pipe_compress() {
                                                    steps.push(serde_json::json!({ "op": "compress" }));
                                                }
                                                if pipe_encrypt() && !pipe_pwd().trim().is_empty() {
                                                    steps.push(serde_json::json!({ "op": "encrypt", "password": pipe_pwd() }));
                                                }
                                                if steps.is_empty() {
                                                    toast.error("Enable at least one action step.");
                                                    return;
                                                }
                                                let api = api.clone();
                                                let sync_out = sync_out.clone();
                                                let fname = pdf_name();
                                                let bytes = pdf_bytes.read().clone();
                                                let pwd = password();
                                                let outn = output_name();
                                                busy.set(true);
                                                spawn(async move {
                                                    match api.pdf_guided_pipeline(&fname, bytes, &steps, &pwd, &outn).await {
                                                        Ok(res) if res.success => {
                                                            let out = res.filename.unwrap_or_default();
                                                            pipe_log.set(res.steps_applied);
                                                            sync_out(out.clone());
                                                            toast.success(format!("Guided pipeline saved: {out}"));
                                                        }
                                                        Ok(res) => toast.error(res.error.unwrap_or_else(|| "Pipeline failed".to_string())),
                                                        Err(e) => toast.error(e),
                                                    }
                                                    busy.set(false);
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Play, size: 14 }
                                        span { if busy() { "Running Pipeline…" } else { "Run Guided Pipeline" } }
                                    }
                                    if !pipe_log.read().is_empty() {
                                        div { class: "acrobat-compress-report",
                                            for (li, entry) in pipe_log.read().iter().enumerate() {
                                                p { key: "pl-{li}", "✓ {entry}" }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "acrobat-panel-scroll",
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
                                            let sync_out = sync_saved_output.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let sync_out = sync_out.clone();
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
                                                            sync_out(out.clone());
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
                    }

                    // 3. Right Expandable Inspector / Thumbnails / Bookmarks / Layers / Measure Drawer
                    if right_drawer_open() {
                        aside { class: "pdfcraft-right-rail acrobat-right-drawer",
                            div { class: "acrobat-drawer-head",
                                strong {
                                    match right_panel() {
                                        RightPanel::Thumbnails => format!("Pages ({card_len})"),
                                        RightPanel::Bookmarks => "Bookmarks / ToC".to_string(),
                                        RightPanel::Layers => format!("Markups ({})", markup_items.read().len()),
                                        RightPanel::Measurements => format!("2D Measures ({})", measurements.read().len()),
                                        RightPanel::Inspector => "Inspector".to_string(),
                                    }
                                }
                                button {
                                    class: "icon-button xs",
                                    title: "Collapse panel",
                                    onclick: move |_| right_drawer_open.set(false),
                                    Icon { kind: IconKind::Close, size: 13 }
                                }
                            }

                            if right_panel() == RightPanel::Thumbnails {
                                {
                                    let tz = thumb_zoom();
                                    let cols = if tz >= 120 { 1 } else if tz <= 75 { 3 } else { 2 };
                                    let page_labels: HashMap<usize, String> = inspect_info
                                        .read()
                                        .as_ref()
                                        .map(|i| {
                                            i.pages
                                                .iter()
                                                .filter(|p| !p.label.is_empty())
                                                .map(|p| (p.page, p.label.clone()))
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    rsx! {
                                        div { class: "pdfcraft-meta-kv", style: "padding: 6px 10px 2px;",
                                            span { "Zoom" }
                                            input {
                                                r#type: "range",
                                                min: "50",
                                                max: "150",
                                                step: "5",
                                                value: "{tz}",
                                                style: "flex:1;min-width:60px;",
                                                oninput: move |e| {
                                                    if let Ok(v) = e.value().parse::<i32>() {
                                                        thumb_zoom.set(v.clamp(50, 150));
                                                    }
                                                },
                                            }
                                            strong { "{tz}%" }
                                        }
                                        div {
                                            class: "acrobat-thumbs-list",
                                            style: "grid-template-columns: repeat({cols}, minmax(0, 1fr));",
                                            for idx in 1..=card_len.max(1) {
                                                {
                                                    let is_cur = active_pg == idx;
                                                    let timg = thumbs.read().get(&idx).cloned();
                                                    let lbl = page_labels.get(&idx).cloned().unwrap_or_else(|| idx.to_string());
                                                    let render_fn = render_active_page.clone();
                                                    rsx! {
                                                        button {
                                                            key: "th-{idx}",
                                                            class: if is_cur { "acrobat-thumb-btn active" } else { "acrobat-thumb-btn" },
                                                            onclick: move |_| {
                                                                current_page.set(idx);
                                                                selected_idx.set(idx.saturating_sub(1));
                                                                render_fn(idx, canvas_zoom());
                                                            },
                                                            if let Some(src) = timg {
                                                                img { class: "acrobat-thumb-img", src: "{src}", alt: "P{idx}" }
                                                            } else {
                                                                div { class: "acrobat-thumb-placeholder", "Page {lbl}" }
                                                            }
                                                            span { class: "acrobat-thumb-num", "{lbl}" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if right_panel() == RightPanel::Bookmarks {
                                {
                                    let toc = inspect_info.read().as_ref().map(|i| i.toc.clone()).unwrap_or_default();
                                    let q = toc_filter.read().trim().to_lowercase();
                                    if toc.is_empty() {
                                        rsx! { p { class: "status-text", "No embedded PDF outline/bookmarks found in this file." } }
                                    } else {
                                        let filtered: Vec<_> = toc
                                            .into_iter()
                                            .filter(|e| q.is_empty() || e.title.to_lowercase().contains(&q))
                                            .collect();
                                        rsx! {
                                            div { style: "padding: 8px 10px 4px;",
                                                input {
                                                    class: "input-field",
                                                    r#type: "search",
                                                    placeholder: "Filter bookmarks…",
                                                    value: "{toc_filter}",
                                                    oninput: move |e| toc_filter.set(e.value()),
                                                }
                                            }
                                            if filtered.is_empty() {
                                                p { class: "status-text", "No bookmarks match \"{toc_filter}\"." }
                                            } else {
                                                div { class: "pdfcraft-outline-list",
                                                    for (bi, entry) in filtered.into_iter().enumerate() {
                                                        {
                                                            let render_fn = render_active_page.clone();
                                                            let pg = entry.page;
                                                            let pad = (entry.level.max(1) - 1) * 10;
                                                            rsx! {
                                                                button {
                                                                    key: "toc-{bi}",
                                                                    class: if active_pg == pg { "pdfcraft-outline-item active" } else { "pdfcraft-outline-item" },
                                                                    style: "padding-left: {8 + pad}px;",
                                                                    onclick: move |_| {
                                                                        current_page.set(pg);
                                                                        view.set(WorkbenchView::Canvas);
                                                                        render_fn(pg, canvas_zoom());
                                                                    },
                                                                    span { "{entry.title}" }
                                                                    span { class: "pdfcraft-rot-chip", "P{pg}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if right_panel() == RightPanel::Layers {
                                {
                                    let doc_layers = inspect_info
                                        .read()
                                        .as_ref()
                                        .map(|i| i.layers.clone())
                                        .unwrap_or_default();
                                    rsx! {
                                        if !doc_layers.is_empty() {
                                            div { class: "pdfcraft-inspector-box",
                                                div { class: "pdfcraft-inspector-section", "PDF Layers (OCG)" }
                                                div { class: "pdfcraft-inspector-list",
                                                    for (li, lname) in doc_layers.into_iter().enumerate() {
                                                        {
                                                            let is_hidden = hidden_layers.read().iter().any(|x| x == &lname);
                                                            let lname_toggle = lname.clone();
                                                            let render_layer = render_active_page.clone();
                                                            rsx! {
                                                                label { key: "ocg-{li}", class: "pdfcraft-inspector-row", style: "cursor:pointer;",
                                                                    span { style: "display:flex;align-items:center;gap:6px;min-width:0;",
                                                                        input {
                                                                            r#type: "checkbox",
                                                                            checked: !is_hidden,
                                                                            onchange: move |_| {
                                                                                hidden_layers.with_mut(|list| {
                                                                                    if let Some(pos) = list.iter().position(|x| x == &lname_toggle) {
                                                                                        list.remove(pos);
                                                                                    } else {
                                                                                        list.push(lname_toggle.clone());
                                                                                    }
                                                                                });
                                                                                render_layer(current_page().max(1), canvas_zoom());
                                                                            },
                                                                        }
                                                                        strong { title: "{lname}", "{lname}" }
                                                                    }
                                                                    span {
                                                                        class: if is_hidden { "pdfcraft-embed-badge warn" } else { "pdfcraft-embed-badge ok" },
                                                                        if is_hidden { "Hidden" } else { "Shown" }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        if has_pdf {
                                            div { style: "display:flex;gap:6px;padding:6px 10px 4px;",
                                                button {
                                                    class: "button secondary sm",
                                                    style: "flex:1;",
                                                    title: "Export comments & markups as XFDF XML",
                                                    onclick: {
                                                        let api_x = api.clone();
                                                        let fname_x = pdf_name();
                                                        let bytes_x = pdf_bytes.read().clone();
                                                        let pwd_x = password();
                                                        let mut ts = toast;
                                                        move |_| {
                                                            let api_c = api_x.clone();
                                                            let fn_c = fname_x.clone();
                                                            let by_c = bytes_x.clone();
                                                            let pw_c = pwd_x.clone();
                                                            spawn(async move {
                                                                match api_c.pdf_xfdf_export(&fn_c, by_c, &pw_c).await {
                                                                    Ok(res) if res.success => {
                                                                        let xfdf_j = serde_json::to_string(&res.xfdf).unwrap_or_else(|_| "\"\"".into());
                                                                        let out_n = serde_json::to_string(&format!("{}.xfdf", fn_c.trim_end_matches(".pdf"))).unwrap_or_else(|_| "\"annotations.xfdf\"".into());
                                                                        let _ = document::eval(&format!(
                                                                            "const url = URL.createObjectURL(new Blob([{xfdf_j}], {{type:'application/vnd.adobe.xfdf'}})); const a = document.createElement('a'); a.href=url; a.download={out_n}; document.body.appendChild(a); a.click(); a.remove(); setTimeout(()=>URL.revokeObjectURL(url), 10000);"
                                                                        ));
                                                                        ts.success(format!("Exported {} annotation(s) to XFDF", res.count));
                                                                    }
                                                                    Ok(res) => ts.error(res.error.unwrap_or_else(|| "XFDF export failed".into())),
                                                                    Err(e) => ts.error(e),
                                                                }
                                                            });
                                                        }
                                                    },
                                                    Icon { kind: IconKind::Download, size: 12 }
                                                    span { "Export XFDF" }
                                                }
                                                button {
                                                    class: "button secondary sm",
                                                    style: "flex:1;",
                                                    title: "Import XFDF XML annotations into this PDF",
                                                    onclick: {
                                                        let api_i = api.clone();
                                                        let sync_i = sync_saved_output.clone();
                                                        let fname_i = pdf_name();
                                                        let bytes_i = pdf_bytes.read().clone();
                                                        let pwd_i = password();
                                                        let out_i = output_name();
                                                        let mut ts = toast;
                                                        move |_| {
                                                            let api_c = api_i.clone();
                                                            let sync_c = sync_i.clone();
                                                            let fn_c = fname_i.clone();
                                                            let by_c = bytes_i.clone();
                                                            let pw_c = pwd_i.clone();
                                                            let on_c = if out_i.trim().is_empty() { "Annotated_XFDF".to_string() } else { out_i.clone() };
                                                            spawn(async move {
                                                                let mut ev = document::eval(
                                                                    "const inp = document.createElement('input');
                                                                     inp.type = 'file'; inp.accept = '.xfdf,.xml,text/xml';
                                                                     inp.onchange = async () => {
                                                                         const f = inp.files && inp.files[0];
                                                                         if (!f) { dioxus.send(''); return; }
                                                                         dioxus.send(await f.text());
                                                                     };
                                                                     inp.click();"
                                                                );
                                                                if let Ok(xml) = ev.recv::<String>().await {
                                                                    if xml.trim().is_empty() {
                                                                        return;
                                                                    }
                                                                    match api_c.pdf_xfdf_import(&fn_c, by_c, &xml, &on_c, &pw_c).await {
                                                                        Ok(res) if res.success => {
                                                                            ts.success(format!("Imported {} XFDF annotation(s)", res.imported));
                                                                            if let Some(saved) = res.filename {
                                                                                sync_c(saved);
                                                                            }
                                                                        }
                                                                        Ok(res) => ts.error(res.error.unwrap_or_else(|| "XFDF import failed".into())),
                                                                        Err(e) => ts.error(e),
                                                                    }
                                                                }
                                                            });
                                                        }
                                                    },
                                                    Icon { kind: IconKind::Upload, size: 12 }
                                                    span { "Import XFDF" }
                                                }
                                            }
                                        }
                                        if markup_items.read().is_empty() {
                                            p { class: "status-text", "Click Highlight, Sticky Note, Stamp, or Redact on the canvas to stage changes here." }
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
                            } else if right_panel() == RightPanel::Measurements {
                                if measurements.read().is_empty() {
                                    p { class: "status-text", "Select Measure 2D in the floating canvas HUD and click two points on any page." }
                                } else {
                                    div { class: "acrobat-measure-stack",
                                        button {
                                            class: "button secondary sm",
                                            onclick: move |_| {
                                                let mut csv = String::from("page,x1_pct,y1_pct,x2_pct,y2_pct,pt,mm,inches\n");
                                                for m in measurements.read().iter() {
                                                    csv.push_str(&format!(
                                                        "{},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.3}\n",
                                                        m.page, m.x1_pct, m.y1_pct, m.x2_pct, m.y2_pct, m.dist_pt, m.dist_mm, m.dist_in
                                                    ));
                                                }
                                                let csv_json = serde_json::to_string(&csv).unwrap_or_else(|_| "\"\"".to_string());
                                                let _ = document::eval(&format!(
                                                    "const blob = new Blob([{csv_json}], {{ type: 'text/csv' }});
                                                     const a = document.createElement('a');
                                                     a.href = URL.createObjectURL(blob);
                                                     a.download = 'pdf_measurements.csv';
                                                     a.click();"
                                                ));
                                                toast.success("Exported measurements.csv");
                                            },
                                            Icon { kind: IconKind::Download, size: 13 }
                                            span { "Export CSV" }
                                        }
                                        for (mi, m) in measurements.read().iter().enumerate() {
                                            div { key: "m-{mi}", class: "pdfcraft-markup-row",
                                                div { class: "pdfcraft-markup-meta",
                                                    span { class: "format-chip", "P{m.page} · {m.dist_mm:.1} mm" }
                                                    span { class: "pdfcraft-markup-txt", "{m.dist_pt:.1} pt ({m.dist_in:.2} in)" }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else if let Some(ref info) = *inspect_info.read() {
                                div { class: "pdfcraft-inspector-box",
                                    div { class: "pdfcraft-inspector-section", "Document" }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Pages" }
                                        strong { "{card_len} (orig {info.page_count})" }
                                    }
                                    if !info.pdf_version.is_empty() {
                                        div { class: "pdfcraft-meta-kv",
                                            span { "PDF Version" }
                                            strong { "PDF {info.pdf_version}" }
                                        }
                                    }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Page Size" }
                                        strong { "{active_pg_dims.0 as i32} × {active_pg_dims.1 as i32} pt" }
                                    }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Tagged PDF" }
                                        strong { if info.tagged { "Yes" } else { "No" } }
                                    }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Form Fields" }
                                        strong { "{info.form_field_count}" }
                                    }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Layers (OCG)" }
                                        strong { "{info.layers.len()}" }
                                    }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Attachments" }
                                        strong { "{info.attachments.len()}" }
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
                                    if !info.creator.trim().is_empty() {
                                        div { class: "pdfcraft-meta-kv",
                                            span { "Creator" }
                                            strong { title: "{info.creator}", "{info.creator}" }
                                        }
                                    }
                                    if !info.producer.trim().is_empty() {
                                        div { class: "pdfcraft-meta-kv",
                                            span { "Producer" }
                                            strong { title: "{info.producer}", "{info.producer}" }
                                        }
                                    }

                                    div { class: "pdfcraft-inspector-section", "Security & Permissions" }
                                    div { class: "pdfcraft-meta-kv",
                                        span { "Status" }
                                        strong { if info.encrypted { "Encrypted" } else { "Unlocked" } }
                                    }
                                    if let Some(ref perms) = info.permissions {
                                        div { class: "pdfcraft-perm-grid",
                                            for (label, allowed) in [
                                                ("Print", perms.print),
                                                ("Print HQ", perms.print_hq),
                                                ("Copy", perms.copy),
                                                ("Modify", perms.modify),
                                                ("Annotate", perms.annotate),
                                                ("Fill Forms", perms.fill_forms),
                                                ("Assemble", perms.assemble),
                                                ("Accessibility", perms.accessibility),
                                            ] {
                                                div {
                                                    key: "{label}",
                                                    class: if allowed { "pdfcraft-perm-pill ok" } else { "pdfcraft-perm-pill denied" },
                                                    span { if allowed { "✓" } else { "✕" } }
                                                    span { "{label}" }
                                                }
                                            }
                                        }
                                        div { class: "pdfcraft-meta-kv",
                                            span { "Open Password" }
                                            strong { if perms.needs_password { "Required" } else { "None" } }
                                        }
                                    }

                                    div { class: "pdfcraft-inspector-section",
                                        "Fonts ({info.embedded_font_count}/{info.font_count} embedded)"
                                    }
                                    if info.fonts.is_empty() {
                                        div { class: "pdfcraft-inspector-empty", "No font records detected." }
                                    } else {
                                        div { class: "pdfcraft-inspector-list",
                                            for (fi, f) in info.fonts.iter().take(40).enumerate() {
                                                div { key: "font-{fi}", class: "pdfcraft-inspector-row",
                                                    div { class: "pdfcraft-inspector-row-main",
                                                        strong { title: "{f.name}", "{f.name}" }
                                                        span { class: "pdfcraft-inspector-sub",
                                                            if f.subset { "{f.font_type} · Subset" } else { "{f.font_type}" }
                                                        }
                                                    }
                                                    span {
                                                        class: if f.embedded { "pdfcraft-embed-badge ok" } else { "pdfcraft-embed-badge warn" },
                                                        if f.embedded { "Embedded" } else { "System" }
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    if !info.layers.is_empty() {
                                        div { class: "pdfcraft-inspector-section", "Layers ({info.layers.len()})" }
                                        div { class: "pdfcraft-inspector-list",
                                            for (li, lname) in info.layers.iter().enumerate() {
                                                div { key: "layer-{li}", class: "pdfcraft-inspector-row",
                                                    strong { title: "{lname}", "{lname}" }
                                                }
                                            }
                                        }
                                    }

                                    if !info.attachments.is_empty() {
                                        div { class: "pdfcraft-inspector-section", "Attachments ({info.attachments.len()})" }
                                        div { class: "pdfcraft-inspector-list",
                                            for (ai, att) in info.attachments.iter().enumerate() {
                                                {
                                                    let att_open_name = att.name.clone();
                                                    let att_save_name = att.name.clone();
                                                    let api_open = api.clone();
                                                    let api_save = api.clone();
                                                    let fname_open = pdf_name();
                                                    let fname_save = pdf_name();
                                                    let bytes_open = pdf_bytes.read().clone();
                                                    let bytes_save = pdf_bytes.read().clone();
                                                    let pwd_open = password();
                                                    let pwd_save = password();
                                                    let toast_open = toast;
                                                    let toast_save = toast;
                                                    rsx! {
                                                        div { key: "att-{ai}", class: "pdfcraft-inspector-row",
                                                            div { class: "pdfcraft-inspector-row-main",
                                                                strong { title: "{att.name}", "{att.name}" }
                                                                span { class: "pdfcraft-inspector-sub",
                                                                    if att.size >= 1024 {
                                                                        "{att.size / 1024} KB"
                                                                    } else {
                                                                        "{att.size} B"
                                                                    }
                                                                }
                                                            }
                                                            div { style: "display:flex;gap:4px;flex-shrink:0;",
                                                                button {
                                                                    class: "icon-button xs",
                                                                    title: "Open attachment in new tab",
                                                                    onclick: move |_| {
                                                                        let api_c = api_open.clone();
                                                                        let fn_c = fname_open.clone();
                                                                        let by_c = bytes_open.clone();
                                                                        let an_c = att_open_name.clone();
                                                                        let pw_c = pwd_open.clone();
                                                                        let mut ts = toast_open;
                                                                        spawn(async move {
                                                                            match api_c.pdf_extract_attachment(&fn_c, by_c, &an_c, &pw_c).await {
                                                                                Ok(res) if res.success && !res.data_b64.is_empty() => {
                                                                                    let b64_j = serde_json::to_string(&res.data_b64).unwrap_or_else(|_| "\"\"".into());
                                                                                    let mime_j = serde_json::to_string(&res.mime).unwrap_or_else(|_| "\"application/octet-stream\"".into());
                                                                                    let _ = document::eval(&format!(
                                                                                        "const bin = atob({b64_j}); const arr = new Uint8Array(bin.length); for (let i=0;i<bin.length;i++) arr[i]=bin.charCodeAt(i); const url = URL.createObjectURL(new Blob([arr], {{type:{mime_j}}})); window.open(url, '_blank', 'noopener'); setTimeout(()=>URL.revokeObjectURL(url), 60000);"
                                                                                    ));
                                                                                }
                                                                                Ok(res) => ts.error(res.error.unwrap_or_else(|| "Failed to open attachment".into())),
                                                                                Err(e) => ts.error(e),
                                                                            }
                                                                        });
                                                                    },
                                                                    Icon { kind: IconKind::ArrowUpRight, size: 12 }
                                                                }
                                                                button {
                                                                    class: "icon-button xs",
                                                                    title: "Extract / download attachment",
                                                                    onclick: move |_| {
                                                                        let api_c = api_save.clone();
                                                                        let fn_c = fname_save.clone();
                                                                        let by_c = bytes_save.clone();
                                                                        let an_c = att_save_name.clone();
                                                                        let pw_c = pwd_save.clone();
                                                                        let mut ts = toast_save;
                                                                        spawn(async move {
                                                                            match api_c.pdf_extract_attachment(&fn_c, by_c, &an_c, &pw_c).await {
                                                                                Ok(res) if res.success && !res.data_b64.is_empty() => {
                                                                                    let b64_j = serde_json::to_string(&res.data_b64).unwrap_or_else(|_| "\"\"".into());
                                                                                    let mime_j = serde_json::to_string(&res.mime).unwrap_or_else(|_| "\"application/octet-stream\"".into());
                                                                                    let name_j = serde_json::to_string(&res.name).unwrap_or_else(|_| "\"attachment\"".into());
                                                                                    let _ = document::eval(&format!(
                                                                                        "const bin = atob({b64_j}); const arr = new Uint8Array(bin.length); for (let i=0;i<bin.length;i++) arr[i]=bin.charCodeAt(i); const url = URL.createObjectURL(new Blob([arr], {{type:{mime_j}}})); const a = document.createElement('a'); a.href = url; a.download = {name_j}; document.body.appendChild(a); a.click(); a.remove(); setTimeout(()=>URL.revokeObjectURL(url), 10000);"
                                                                                    ));
                                                                                    ts.success(format!("Extracted {}", res.name));
                                                                                }
                                                                                Ok(res) => ts.error(res.error.unwrap_or_else(|| "Failed to extract attachment".into())),
                                                                                Err(e) => ts.error(e),
                                                                            }
                                                                        });
                                                                    },
                                                                    Icon { kind: IconKind::Download, size: 12 }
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
                    }

                    // 4. Far-Right Slim Acrobat Vertical Navigation & Zoom Rail
                    aside { class: "acrobat-right-strip",
                        div { class: "acrobat-strip-group",
                            for (rp, rtip, rico) in [
                                (RightPanel::Thumbnails, "Page Thumbnails", IconKind::Grid),
                                (RightPanel::Bookmarks, "Bookmarks / ToC", IconKind::List),
                                (RightPanel::Layers, "Markup Layers", IconKind::Layers),
                                (RightPanel::Measurements, "2D Measurements", IconKind::AspectRatio),
                                (RightPanel::Inspector, "Document Inspector", IconKind::InfoCircle),
                            ] {
                                button {
                                    key: "{rtip}",
                                    class: if right_drawer_open() && right_panel() == rp { "acrobat-strip-btn active" } else { "acrobat-strip-btn" },
                                    title: "{rtip}",
                                    onclick: move |_| {
                                        if right_drawer_open() && right_panel() == rp {
                                            right_drawer_open.set(false);
                                        } else {
                                            right_panel.set(rp);
                                            right_drawer_open.set(true);
                                        }
                                    },
                                    Icon { kind: rico, size: 15 }
                                }
                            }
                        }

                        div { class: "acrobat-strip-stepper",
                            div { class: "acrobat-page-box", "{active_pg}" }
                            span { class: "acrobat-page-total", "{card_len}" }
                            button {
                                class: "acrobat-strip-btn",
                                disabled: active_pg <= 1,
                                title: "Previous page",
                                onclick: {
                                    let render_fn = render_active_page.clone();
                                    move |_| {
                                        let nxt = active_pg.saturating_sub(1).max(1);
                                        current_page.set(nxt);
                                        render_fn(nxt, canvas_zoom());
                                    }
                                },
                                Icon { kind: IconKind::ArrowUp, size: 14 }
                            }
                            button {
                                class: "acrobat-strip-btn",
                                disabled: active_pg >= card_len.max(1),
                                title: "Next page",
                                onclick: {
                                    let render_fn = render_active_page.clone();
                                    move |_| {
                                        let nxt = (active_pg + 1).min(card_len.max(1));
                                        current_page.set(nxt);
                                        render_fn(nxt, canvas_zoom());
                                    }
                                },
                                Icon { kind: IconKind::ArrowDown, size: 14 }
                            }
                            button {
                                class: "acrobat-strip-btn",
                                title: "Rotate Canvas +90°",
                                onclick: move |_| canvas_rotate.set((canvas_rotate() + 90) % 360),
                                Icon { kind: IconKind::Rotate, size: 14 }
                            }
                            button {
                                class: if read_layout() != ReadLayout::Single { "acrobat-strip-btn active" } else { "acrobat-strip-btn" },
                                style: "font-size: 10px; font-weight: 700;",
                                title: "Reading layout: Single (1P) / Two-Up Facing (2P) / Continuous (All)",
                                onclick: {
                                    let render_fn = render_active_page.clone();
                                    move |_| {
                                        let nxt = read_layout().next();
                                        read_layout.set(nxt);
                                        if nxt == ReadLayout::TwoUp {
                                            render_fn(active_pg, canvas_zoom());
                                        }
                                    }
                                },
                                "{read_layout().short_label()}"
                            }
                            button {
                                class: if canvas_fit_width() { "acrobat-strip-btn active" } else { "acrobat-strip-btn" },
                                title: "Fit Width",
                                onclick: move |_| canvas_fit_width.set(!canvas_fit_width()),
                                Icon { kind: IconKind::Maximize, size: 14 }
                            }
                            button {
                                class: "acrobat-strip-btn",
                                title: "Zoom In",
                                onclick: {
                                    let render_fn = render_active_page.clone();
                                    move |_| {
                                        canvas_fit_width.set(false);
                                        let nz = (canvas_zoom() + 0.2).min(2.4);
                                        canvas_zoom.set(nz);
                                        render_fn(active_pg, nz);
                                    }
                                },
                                Icon { kind: IconKind::ZoomIn, size: 14 }
                            }
                            button {
                                class: "acrobat-strip-btn",
                                title: "Zoom Out",
                                onclick: {
                                    let render_fn = render_active_page.clone();
                                    move |_| {
                                        canvas_fit_width.set(false);
                                        let nz = (canvas_zoom() - 0.2).max(0.6);
                                        canvas_zoom.set(nz);
                                        render_fn(active_pg, nz);
                                    }
                                },
                                Icon { kind: IconKind::ZoomOut, size: 14 }
                            }
                        }
                    }
                }
            }
        }
    }
}
