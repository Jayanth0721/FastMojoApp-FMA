//! Pure types, tool catalog constants, and geometry/history helpers for `pdf_workbench`.

use dioxus::prelude::*;

use crate::api::types::PdfInspectResponse;
use crate::components::icons::IconKind;

/// Scale a logical PDF zoom by the device pixel ratio so rendered page images
/// stay crisp on HiDPI displays (the CSS sheet still sizes by the logical zoom).
pub(super) fn pdf_render_zoom(logical_zoom: f64) -> f64 {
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
pub(super) enum TopMode {
    AllTools,
    Read,
    Edit,
    Convert,
    ESign,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum WorkbenchView {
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
pub(super) enum CanvasTool {
    Select,
    Comment,
    Highlight,
    Text,
    Redact,
    Stamp,
    Measure,
}

impl CanvasTool {
    pub(super) fn label(&self) -> &'static str {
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
pub(super) enum RightPanel {
    Thumbnails,
    Bookmarks,
    Layers,
    Measurements,
    Inspector,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ReadLayout {
    Single,
    TwoUp,
    Continuous,
}

impl ReadLayout {
    pub(super) fn short_label(&self) -> &'static str {
        match self {
            ReadLayout::Single => "1P",
            ReadLayout::TwoUp => "2P",
            ReadLayout::Continuous => "All",
        }
    }
    pub(super) fn next(&self) -> ReadLayout {
        match self {
            ReadLayout::Single => ReadLayout::TwoUp,
            ReadLayout::TwoUp => ReadLayout::Continuous,
            ReadLayout::Continuous => ReadLayout::Single,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct WorkbenchCard {
    pub(super) uid: usize,
    pub(super) source_page: usize,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) rotate: i32,
    pub(super) preview: String,
}

#[derive(Clone, PartialEq)]
pub(super) struct MeasureEntry {
    pub(super) page: usize,
    pub(super) x1_pct: f64,
    pub(super) y1_pct: f64,
    pub(super) x2_pct: f64,
    pub(super) y2_pct: f64,
    pub(super) dist_pt: f64,
    pub(super) dist_mm: f64,
    pub(super) dist_in: f64,
}

pub(super) struct PaletteToolDef {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) hint: &'static str,
    pub(super) color_cls: &'static str,
    pub(super) icon: IconKind,
}

pub(super) const ALL_PALETTE_TOOLS: &[PaletteToolDef] = &[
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
pub(super) struct CardHistoryEntry {
    pub(super) label: String,
    pub(super) cards: Vec<WorkbenchCard>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn hydrate_from_inspect(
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

pub(super) fn push_undo(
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

pub(super) fn client_pct_from_rect(cx: f64, cy: f64, rect: [f64; 4]) -> (f64, f64) {
    let w = rect[2].max(1.0);
    let h = rect[3].max(1.0);
    let xp = (((cx - rect[0]) / w) * 100.0).clamp(0.5, 99.0);
    let yp = (((cy - rect[1]) / h) * 100.0).clamp(0.5, 99.0);
    (xp, yp)
}

pub(super) fn marquee_rect(start: (f64, f64), cur: (f64, f64)) -> (f64, f64, f64, f64) {
    let x0 = start.0.min(cur.0).clamp(0.5, 98.0);
    let y0 = start.1.min(cur.1).clamp(0.5, 98.0);
    let x1 = start.0.max(cur.0).clamp(0.5, 99.5);
    let y1 = start.1.max(cur.1).clamp(0.5, 99.5);
    (x0, y0, (x1 - x0).max(0.5), (y1 - y0).max(0.5))
}

pub(super) fn compute_drag_box(start: (f64, f64), end: (f64, f64), def_w: f64, def_h: f64) -> (f64, f64, f64, f64) {
    let dx = (end.0 - start.0).abs();
    let dy = (end.1 - start.1).abs();
    if dx < 1.5 && dy < 1.5 {
        (start.0.clamp(1.0, 95.0), start.1.clamp(1.0, 95.0), def_w, def_h)
    } else {
        let (x, y, w, h) = marquee_rect(start, end);
        (x, y, w.clamp(2.0, 98.0), h.clamp(1.5, 96.0))
    }
}
