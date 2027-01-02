//! Standalone PDF Studio page.
//! Extracted from the File Converter (convert.rs) so Convert stays focused on format
//! conversion while PDF Studio holds merge/split/sign/OCR/edit and high-DPI canvas editing.

use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::Route;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::pdf_workbench::PdfWorkbenchPanel;

/// Standalone PDF Studio page (formerly the Workbench tab inside Convert).
///
/// Merges, splits, signs, OCRs, edits, redacts, compresses, and organizes PDFs
/// through the high-DPI PyMuPDF canvas workbench. Convert stays at `/convert` for
/// pure format conversion; PDF Studio lives at `/pdf-studio`.
#[component]
pub fn PdfStudio() -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let nav = use_navigator();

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
                    h1 { "PDF Studio" }
                    p { "Merge, split, sign, OCR, edit, redact, compress, and organize PDFs on the high-DPI canvas workbench." }
                }
            }
            // PDF Workbench panel (full-featured Acrobat-style workbench)
            PdfWorkbenchPanel {
                on_complete,
            }
        }
    }
}
