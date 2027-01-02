//! Standalone PDF Studio page.
//! Extracted from the File Converter (convert.rs) so Convert stays focused on format
//! conversion while PDF Studio holds merge/split/sign/OCR/edit and high-DPI canvas editing.

use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::Route;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::pdf_workbench::PdfWorkbenchPanel;

/// Isometric PDF Workbench / Studio icon modeled after the user's reference:
/// central stacked document bundle with a blue strap linked to 3 surrounding open folders.
pub fn pdf_studio_iso_icon(size: u32) -> Element {
    rsx! {
        svg {
            view_box: "0 0 64 64",
            width: "{size}",
            height: "{size}",
            fill: "none",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            /* Connector rods linking center stack to 3 outer folders */
            line { x1: "25", y1: "28", x2: "15", y2: "21", stroke: "#64748b", stroke_width: "2.2" }
            line { x1: "26", y1: "36", x2: "15", y2: "43", stroke: "#64748b", stroke_width: "2.2" }
            line { x1: "39", y1: "36", x2: "49", y2: "43", stroke: "#64748b", stroke_width: "2.2" }
            /* Top-left open folder */
            polygon { points: "6,10 12,13 18,9 18,22 6,28", fill: "#334155", stroke: "#1e293b", stroke_width: "1.1" }
            polygon { points: "8,12 16,10 16,20 8,24", fill: "#e2e8f0" }
            polygon { points: "9,15 19,10 19,23 9,28", fill: "#475569", stroke: "#1e293b", stroke_width: "1.1" }
            /* Bottom-left open folder */
            polygon { points: "5,36 11,39 17,35 17,48 5,54", fill: "#475569", stroke: "#1e293b", stroke_width: "1.1" }
            polygon { points: "7,38 15,36 15,46 7,50", fill: "#f1f5f9" }
            polygon { points: "8,41 18,36 18,49 8,54", fill: "#64748b", stroke: "#1e293b", stroke_width: "1.1" }
            /* Bottom-right open folder */
            polygon { points: "46,35 52,39 58,36 58,54 46,48", fill: "#334155", stroke: "#1e293b", stroke_width: "1.1" }
            polygon { points: "48,37 56,39 56,50 48,46", fill: "#e2e8f0" }
            polygon { points: "46,37 55,42 55,54 46,49", fill: "#475569", stroke: "#1e293b", stroke_width: "1.1" }
            /* Center stacked white documents (bottom, middle, top) */
            polygon { points: "21,36 32,42 43,36 43,39.5 32,45.5 21,39.5", fill: "#cbd5e1", stroke: "#94a3b8", stroke_width: "0.9" }
            polygon { points: "21,31 32,37 43,31 43,34.5 32,40.5 21,34.5", fill: "#e2e8f0", stroke: "#94a3b8", stroke_width: "0.9" }
            polygon { points: "21,26 32,20 43,26 32,32", fill: "#f8fafc", stroke: "#cbd5e1", stroke_width: "1" }
            polygon { points: "21,26 32,32 32,35.5 21,29.5", fill: "#e2e8f0", stroke: "#94a3b8", stroke_width: "0.9" }
            polygon { points: "32,32 43,26 43,29.5 32,35.5", fill: "#cbd5e1", stroke: "#94a3b8", stroke_width: "0.9" }
            /* Blue center binding strap */
            polygon { points: "27,22.8 31.2,20.5 41.2,27 37,29.3", fill: "#3b82f6" }
            polygon { points: "27,29.3 31.2,31.6 31.2,45 27,42.7", fill: "#2563eb" }
            polygon { points: "31.2,31.6 35.5,29.3 35.5,42.7 31.2,45", fill: "#1d4ed8" }
        }
    }
}

/// Standalone PDF Studio page (formerly the Workbench tab inside Convert).
///
/// Merges, splits, signs, OCRs, edits, redacts, compresses, and organizes PDFs
/// through the high-DPI PyMuPDF canvas workbench. Convert stays at `/convert` for
/// pure format conversion; PDF Studio lives at `/pdf-studio`.
#[derive(Clone, PartialEq, serde::Deserialize)]
struct RecentDocEntry {
    name: String,
    #[serde(default)]
    ext: String,
}

#[component]
pub fn PdfStudio() -> Element {
    let api = use_api_client();
    let toast = use_toast();
    let nav = use_navigator();
    let mut recent_docs = use_signal(Vec::<RecentDocEntry>::new);

    use_effect(move || {
        spawn(async move {
            let mut ev = document::eval(
                r#"try { dioxus.send(localStorage.getItem('fma_recent_docs') || '[]'); } catch (_) { dioxus.send('[]'); }"#,
            );
            if let Ok(raw) = ev.recv::<String>().await {
                if let Ok(list) = serde_json::from_str::<Vec<RecentDocEntry>>(&raw) {
                    recent_docs.set(list);
                }
            }
        });
    });

    let on_complete = {
        let api = api.clone();
        move |saved_filename: String| {
            let api = api.clone();
            let saved_filename = saved_filename.clone();
            let mut toast = toast.clone();
            spawn(async move {
                if api.list_converted().await.is_ok() {
                    toast.success(format!("Saved: {saved_filename}"));
                }
            });
        }
    };

    rsx! {
        section { class: "workspace-page pdf-studio-page",
            // Compact page header
            div { class: "page-header-bar",
                div { class: "page-header-left",
                    button {
                        class: "icon-button",
                        r#type: "button",
                        title: "Back to Home",
                        aria_label: "Back to Home",
                        onclick: move |_| {
                            let _ = nav.push(Route::Home {});
                        },
                        Icon { kind: IconKind::ChevronLeft, size: 18 }
                    }
                    h1 { "File Studio" }
                    p { "Open, edit, merge, split, sign, OCR, redact, compress, and organize PDF, PPT, and DOCX documents." }
                }
                button {
                    class: "secondary-button",
                    r#type: "button",
                    title: "View saved PDFs in Converted",
                    onclick: move |_| {
                        let _ = nav.push(Route::Converted {});
                    },
                    "Saved PDFs"
                }
            }
            // PDF Workbench panel (full-featured Acrobat-style workbench)
            PdfWorkbenchPanel {
                on_complete,
            }

            if !recent_docs().is_empty() {
                div { class: "card", style: "margin-top: 14px; padding: 14px 16px;",
                    div { style: "display:flex;align-items:center;justify-content:space-between;margin-bottom:10px;",
                        h3 { style: "margin:0;font-size:0.95rem;", "Recent documents" }
                        button {
                            class: "secondary-button",
                            r#type: "button",
                            onclick: move |_| {
                                recent_docs.set(Vec::new());
                                let _ = document::eval("try { localStorage.removeItem('fma_recent_docs'); } catch (_) {}");
                            },
                            "Clear"
                        }
                    }
                    div { style: "display:flex;flex-direction:column;gap:6px;",
                        for doc in recent_docs().iter() {
                            div {
                                key: "{doc.name}",
                                style: "display:flex;align-items:center;gap:10px;padding:8px 10px;border-radius:10px;background:rgba(255,255,255,0.04);",
                                span {
                                    style: "font-size:0.68rem;font-weight:700;padding:2px 7px;border-radius:6px;background:rgba(56,189,248,0.18);color:#38bdf8;",
                                    "{doc.ext}"
                                }
                                span {
                                    style: "font-size:0.86rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;",
                                    "{doc.name}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
