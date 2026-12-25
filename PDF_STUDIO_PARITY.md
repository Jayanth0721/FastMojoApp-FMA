# FastMojo PDF Studio — Acrobat UI & `storytold/pdfcraft` Parity Roadmap

Target visual layout: **Adobe Acrobat Studio Chrome** (Darkroom Document Canvas, Top Mode Header Strip, Scrollable Color-Coded "All Tools" Panel, Floating Canvas Tool HUD Pill, and Right Slim Navigation + Zoom/Stepper Rail) combined with **100% offline engine parity** inspired by [`storytold/pdfcraft`](https://github.com/storytold/pdfcraft).

---

## 1. Studio Chrome & UI Layout Parity (Acrobat Reference)

| Area | Reference Element | Status | Notes / Location |
| --- | --- | --- | --- |
| **Top Bar** | Document tab pill (`filename.pdf`), `All tools` / `Read` / `Edit` / `Organize & Convert` / `E-Sign` mode tabs | Done | `frontend/src/pages/pdf_workbench.rs` (`acrobat-top-bar`) |
| **Top Actions** | Live **Find text or tools** input, Apply/Save/Export, Match navigator | Done | `pdf_workbench.rs` + `/api/pdf/search` |
| **Left Drawer** | Scrollable **"All tools"** list with color-coded icons (`Edit PDF`, `Organize pages`, `Combine`, `E-Sign`, `Scan & OCR`, `Protect`, `Redact`, `Compress`, `Comments`, `Highlight`, `Stamp`, `Measure 2D`, `Prepare a form`, `Compare files`, `Split ZIP`, `Reader`) + toggle collapse | Done | `pdf_workbench.rs` (`acrobat-tools-drawer`) |
| **Canvas Tool HUD** | Floating dark vertical tool pill inside left edge of canvas (`Select/Pan` active blue, `Sticky Note`, `Highlight`, `Add Text`, `Redact`, `Stamp`, `Measure 2D`, `E-Sign`) | Done | `pdf_workbench.rs` (`acrobat-floating-hud`) |
| **Center Canvas** | Neutral darkroom canvas backdrop (`#2f3137`) + crisp centered PDF page with drop shadow, live click placement & search highlights | Done | PyMuPDF PNG render (`/api/pdf/render-page`) |
| **Right Vertical Rail** | Tool switcher icons (`Thumbnails`, `Bookmarks/ToC`, `Markup Layers`, `2D Measurements`, `Inspector`) + compact Page Stepper (`1 / N`), Rotate, Fit Width, Zoom `-`/`+` | Done | `pdf_workbench.rs` (`acrobat-right-drawer` & `acrobat-right-strip`) |

---

## 2. Feature & Engine Parity Matrix vs. `storytold/pdfcraft`

### Core Document & Rendering Engine (`backend/services/pdf_studio.py`)
- [x] **Inspect PDF Metadata & Dimensions**: Page count, `width × height` in points, rotation state, encryption flag, title/author/subject (`inspect_pdf`).
- [x] **High-DPI Server Page Rasterization (`/api/pdf/render-page` & `/api/pdf/thumbnails`)**: Crisp per-page PNG rendering & batch thumbnails powered by PyMuPDF (`pymupdf`) with zoom scaling and encrypted PDF unlock support.
- [x] **Bookmarks / Table of Contents Extraction (`inspect_pdf` upgrade)**: Extract full hierarchical outline (`get_toc()`) for clickable ToC navigation in the Right Drawer.
- [x] **Fast Find / Search-as-you-Type (`/api/pdf/search`)**: Search across all pages returning page numbers, snippets, and normalized bounding boxes for canvas highlight overlays.
- [x] **Compress & Garbage-Collected Rewrite (`/api/pdf/compress`)**: Clean duplicate streams, deflate compression, and object sanitization via PyMuPDF (`garbage=4, deflate=True, clean=True`).

### Visual Organization & Fearless Edits
- [x] **Card-Based Page Organization**: Reorder, swap, rotate (`+90°`), duplicate, reverse, reset, and delete pages (`apply_page_cards`).
- [x] **Multi-Step Undo / Redo Stacks**: 30-level in-memory card state history (`undo_stack` / `redo_stack`).
- [x] **Live Visual Card Thumbnails**: Card sheets render live PNG thumbnails from `/api/pdf/thumbnails` with snippet fallback.
- [x] **Merge & Split**: Combine multiple PDFs (`merge_pdfs`) and chunk-split into ZIP packages (`split_pdf_to_zip`).

### Editing, Markup & True Security
- [x] **Direct Click-on-Page Interactive Placement**: Click directly on the rendered PDF page in the Center Canvas (`#acrobat-page-sheet`) to place Highlights, Redactions, Sticky Notes, Stamps, Text Annotations, or 2D Measurements at exact `(x_pct, y_pct)` coordinates.
- [x] **True Two-Phase Structural Redaction**: `apply_pdf_markup(..., kind="redact")` uses PyMuPDF `page.add_redact_annot(...)` + `page.apply_redactions()` so underlying text/vectors are physically purged from the PDF content stream.
- [x] **2D Calibrated Measurement Tool (CSV Export)**: Click two points on any page to compute real distance in `pt`, `mm`, `in` and export `pdf_measurements.csv` cleanly from the Measurements drawer.
- [x] **Handwritten E-Signature Pad & Text Overlay**: Draw/upload signature PNG with white-background stripping (`stamp_image_or_signature`) and text stamps (`annotate_pdf_text`).
- [x] **AES-256 Encryption, Unlock & Metadata Sanitation**: Native MuPDF `PDF_ENCRYPT_AES_256` encryption, unlocking, metadata editing, and clean object-graph rewrite (`update_pdf_security_and_meta`).
- [x] **Scan Images to PDF & Offline OCR**: Multi-image -> A4/Letter/Auto PDF with scan enhancement (`images_to_pdf`) + offline Windows WinRT / Tesseract OCR extraction to TXT/DOCX (`run_ocr_on_file`).

### Longer-Term Roadmap (`storytold/pdfcraft` Phase 2+)
- [x] **Interactive AcroForm Authoring & Form Filling (`WorkbenchView::Forms`)**: Inspect fillable widgets, fill text/checkbox fields, click-to-place new form fields (`Text Box` / `Checkbox`), and flatten forms (`doc.bake()`).
- [x] **Document Diff / Compare Files (`WorkbenchView::Compare`)**: Side-by-side PNG visual page comparison + line-level unified text diff between two PDF revisions.
- [x] **PDF/A Archival Validation & Digital Certificate Signing (`WorkbenchView::Certificates` & `WorkbenchView::Standards`)**: Sign PDFs with PKCS#12 (`.pfx`/`.p12`) or local X.509 RSA-2048 certs via ISO 32000 `/ByteRange` PKCS#7, verify signatures, and audit/sanitize to PDF/A-1b XMP compliance.
- [x] **One-Click Guided PDF Pipelines (`WorkbenchView::Guided`)**: Chain stamp, page numbers, PDF/A cleanup, compress, and AES-256 encryption into reusable actions.
- [x] **Headless CLI & Local Automation Schema**: Expose `backend/services/pdf_studio.py` subcommands via `python -m backend.pdf_cli` (`schema`, `inspect`, `compress`, `merge`, `split`, `standards`, `ocr`, `guided-pipeline`, `batch`).

### Newly Identified Gaps vs. `storytold/pdfcraft` (`24k★`, 36 crates)
- [x] **Incremental / Atomic Save & Crash Recovery Autosave**: Preserve original bytes on save, temp-file atomic swap, dirty-tab indicator dot, 1-minute autosave & recovery prompt (keeping encrypted PDFs encrypted on disk).
- [x] **Reading Layouts & Deep Navigation**: Single / Two-Up Facing / Continuous layout toggle (`1P` / `2P` / `All`), bookmark title search, PDF page labels (`i, ii, 1, 2…`), and thumbnail zoom slider (`50–150%`).
- [x] **Optional Content Layers (OCG)**: Toggle PDF layers on/off with live page re-render.
- [x] **Embedded File Attachments**: List, open, and extract embedded attachments inside PDFs.
- [x] **Threaded Comments & XFDF**: Reply threads on annotations, restyle/delete, and XFDF annotation import/export.
- [x] **Full Document Properties Inspector**: Embedded font list + embedding status, PDF version, tags, fields, layers, attachments, and granular permission matrix (user vs owner password).
- [x] **OCR Pre-Cleanup & Confidence Verify UI**: Auto-rotate/deskew/denoise/binarize before OCR, confidence-colored word boxes, suspect navigation, and manual correction before committing searchable PDF.
- [x] **Lossless Combine / Extract / Split Preservation**: Nest per-file source bookmarks under merged parent bookmarks, rewire internal links/destinations, and preserve interactive forms, layers, and attachments.
- [x] **Named Undo/Redo History**: Human-readable step labels (e.g. `Undo Rotate pages`) and undo persisting across saves.
- [x] **Specialized Print/Compliance Crates (`a11y`, `preflight`, `print`, `xfa`)**: Accessibility tag/lang/title audit, print preflight (unembedded fonts, low-DPI images, mixed orientations), and XFA form detection via `/api/pdf/preflight`.

---

## 3. Verification Status
1. **Dioxus Release Build & Sync**: `dx.exe build --web --release` synced cleanly to `frontend/dist/public/`.
2. **CSS & Asset Audit**: `audit.py` confirmed `CSS_MISSING: []` and HTTP `200` on `/`, CSS, bundled fonts, `anime.min.js`, `motion.js`, and `.wasm`.
3. **Backend Test Suite**: `tests/test_app.py` and `tests/test_pdf_studio.py` verify scan-to-PDF, inspect/ToC, merge, organize, page numbers, stamps, text annotations, OCR, cards, structural redaction, render-page, thumbnails, text search, AES-256 encryption/unlock, compress, and ZIP split (`7/7` tests passing).
