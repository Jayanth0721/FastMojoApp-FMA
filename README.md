# FastMojoApp (FMA) ⚡ v3.2.0

> **Formerly `3in1.py` → `Streamlit_Page-3.1` → `FastMojoApp (FMA)`** (`FastMojoApp-FMA` on GitHub)

A fast, offline-first desktop and web productivity suite uniting a **File & All-in-One PDF Workbench**, **Theatre Media & Windows-11-Style Photo Studio**, **Connected Knowledge Vault**, and **Home Server / NAS Sync** — built with **FastAPI (Python 3.12)**, **Dioxus 0.7 (Rust / WebAssembly)**, **Anime.js**, and **PyWebView**.

---

## 📖 Project Evolution: From `3in1.py` to `FastMojoApp (FMA)`

FastMojoApp grew out of a simple goal: replace three separate everyday desktop tools with one clean, private local app.

| Stage | Name | Stack & What Changed |
| :--- | :--- | :--- |
| **v1 — Prototype** | `3in1.py` | Started as a single Python **Streamlit** script (`streamlit run 3in1.py`) combining media playback, basic file/PDF conversion (`PyPDF2`, `Pillow`, `pydub`, `python-docx`, `comtypes`), and basic notes. |
| **v2 — Multi-Module Web** | `Streamlit_Page-3.1` | Split into structured backend modules and static web utilities as Streamlit's rerun lifecycle hit bottlenecks for instant zero-upload 4K media playback, interactive drawing/signing, and responsive sidebars. |
| **v3 — Current Architecture** | **`FastMojoApp (FMA)`** (`FastMojoApp-FMA`) | Re-architected cleanly into **FastAPI** + **Dioxus 0.7 (Rust/WASM)** + **PyWebView** with GPU-composited **Anime.js** motion, HTTP 206 byte-range video streaming, an all-in-one PDF Workbench, Keep-style quick notes + `.txt`/`.md` Vault, and a desktop-style Setup Wizard. |

> **Repository Naming Note:** GitHub repository URLs do not permit parentheses `(` `)`, so `Streamlit_Page-3.1` was renamed to **`FastMojoApp-FMA`** while the application brand is **`FastMojoApp (FMA)`**.

---

## 🌟 Core Workspaces & Capabilities

### 1. File & All-in-One PDF Studio
- **Format Converter**: Batch-convert Documents (`PDF ↔ DOCX/PPTX/TXT/MD/HTML`), Images (`PNG ↔ JPG/JPEG/WEBP/BMP/TIFF/GIF/ICO/PDF`), Spreadsheets/Data (`CSV ↔ XLSX/JSON/HTML`), and Media (`MP4/MKV/MOV/AVI/WEBM`, `MP3/WAV/AAC/FLAC/OGG/M4A/MP4A`) with quality, Lanczos scaling, audio bitrate controls, and 1-click Batch ZIP export.
- **Unified PDF Workbench (All-in-One)** *(inspired by `pdfcraft`)*: Load a PDF once and work across all modes without re-uploading — edits automatically reload live into the Workbench:
  - **Cards & Organize**: Visual page cards with Undo/Redo, rotate (`+90°`), duplicate, reverse, reorder, remove, and export.
  - **Sign & Text**: Interactive HTML5 canvas **E-Signature Pad** (black/blue/red ink + timestamp caption), transparent **Image/Logo Stamp**, and **Insert / Whiteout-Replace Text**.
  - **Markup & Redact**: Visual highlights, redaction blackouts, sticky notes, and stamp badges.
  - **Merge, Page # & Watermark**: Combine multiple PDFs, apply `Page {n} of {total}` templates, or add diagonal watermarks.
  - **Offline OCR**: Local on-device OCR extraction (`Windows WinRT` / `.TXT`, `.DOCX`, Searchable `.PDF`).
  - **Reader, AES-256 Security, Metadata & Split ZIP**: Built-in live PDF reader, password lock/unlock, metadata editing, and chunked ZIP export.
- **Scan & Image → PDF**: Combine multiple photos or document scans into a clean PDF with optional B&W/contrast enhancement.

### 2. Media Theatre & Photo Viewer
- **Zero-Upload Direct Play**: Streams local videos, audio (`MP3`, `WAV`, `FLAC`, `OGG`, `M4A`, `MP4A`, `AAC`, `WMA`), and images straight from disk via `URL.createObjectURL` with HTTP `206 Partial Content` / `Accept-Ranges: bytes` support for server files.
- **Theatre Video Player**: Click & drag timeline scrubbing with customizable seekbar themes (**Circle**, **Vertical Bar**, **F1 Car + Road**, **Bus**, or **Custom Photo/Sticker**), **Multi-Audio Language Track Switcher** with persisted default language preference, **Graphical Aspect Ratio Comparison View** (`Fit`, `Fill`, `1.43:1 IMAX`, `16:9`, `4:3`, `21:9`), centered rounded-box transport controls, categorized toolbar (`Audio & Subs`, `Playback`, `View`, `Tools`), HW/HW+/SW modes, Web Audio 5-band Equalizer + volume boost, lip-sync & subtitle offset/styling, screenshot capture, lossless FFmpeg clip trim, and kid Screen Lock.
- **Windows 11–Style Photo Viewer**: Zoom, rotate, flip, vivid/mono/warm filters, slideshow, direct **Delete** inside the viewer, **Info (`i`) Drawer** (quick actions, inline file rename, formatted date/time, pixel dimensions, DPI/bit depth, copyable folder location), and **Share** dialog (Nearby/System Share, Copy Link, Copy Image bitmap, Email, New Tab, Download, send to File Studio).

### 3. Knowledge Vault & Keep Quick Notes
- **Dual Mode Workspace**: Full folder tree supporting both **Markdown (`.md`)** and **Plain Text (`.txt`)** files with live split preview.
- **Quick Notes Board**: Google Keep–style pinned & color-tagged cards with instant export to `.txt`.
- **Wikilinks & Interactive SVG Graph**: Automatic `[[wikilink]]` resolution, backlinks, and Anime.js stroke-drawn SVG Knowledge Graph.

### 4. Workspace Setup Wizard, Custom Storage & UI Shell
- **Installer-Style Setup Wizard**: On first launch (or anytime from Settings), pick a custom destination folder via native OS folder browser, configure local module permissions, and auto-create `uploads/`, `converted/`, and `vault/`.
- **Edit Storage Directories Live**: Change `Workspace Root`, `Uploads`, `Converted`, or `Vault` paths right inside **Settings** without restarting.
- **Shell & Motion**: Fixed full-height sidebar navigation with collapse-to-fullscreen workspace expansion, dedicated Settings gear & menu-bar Refresh, `Inter` + `Plus Jakarta Sans` typography, Light/Dark themes, `Ctrl+K` Command Palette, and GPU-composited **Anime.js** choreography (`prefers-reduced-motion` aware).

### 5. Cloud & Home Server / NAS Integrations
- Connect **CasaOS**, **TrueNAS**, **WebDAV**, or pre-configured **Google Drive** / **Dropbox** profiles, inspect status pings, and browse/import media cleanly over LAN.

---

## 📁 Supported Conversion Formats

| Category | Input Formats | Target Formats |
| :--- | :--- | :--- |
| **Documents** | `PDF`, `DOCX`, `PPTX`, `PPT`, `TXT`, `MD` | `PDF`, `DOCX`, `PPTX`, `TXT`, `MD`, `HTML` |
| **Images** | `PNG`, `JPG`, `JPEG`, `WEBP`, `BMP`, `TIFF`, `GIF`, `ICO` | `JPG`, `PNG`, `WEBP`, `PDF`, `BMP`, `ICO` (`MP4` from `GIF`) |
| **Media (Video)** | `MP4`, `MKV`, `MOV`, `AVI`, `WEBM` | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG`, `M4A`, `MP4A`, `GIF`, `MP4`, `WEBM` |
| **Media (Audio)** | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG`, `M4A`, `MP4A`, `WMA` | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG`, `M4A`, `MP4A` |
| **Data & Sheets** | `CSV`, `JSON` | `XLSX` (Excel), `JSON`, `HTML Table`, `CSV`, `TXT` |
| **Archives** | Any converted files / split PDFs | `.zip` batch / split archives |

---

## 🚀 Quick Start & Launchers

### Option A: 1-Click Launchers (Windows)
- **Native Desktop App (PyWebView)**: Double-click [launch_desktop.bat](launch_desktop.bat)
- **Browser Web App (Uvicorn)**: Double-click [launch_web.bat](launch_web.bat)

### Option B: Command Line

1. **Sync the Python Environment (`uv`)**:
```bash
uv sync
```

2. **Build the Dioxus WASM Frontend**:
```bash
cd frontend
..\.tools\dioxus\bin\dx.exe build --web --release
cd ..
```

3. **Start the Web Server**:
```bash
uv run uvicorn app:app --host 127.0.0.1 --port 8000
```
Open `http://127.0.0.1:8000` in your browser.

4. **Or Launch the Native Desktop Window**:
```bash
uv run python desktop.py
```

---

## 🧪 Testing

Run the full automated test suite (health & dynamic storage API, SPA routes, media CRUD & byte-range headers, PNG ↔ JPG & format checks, vault `.md`/`.txt`/Keep notes, PDF Workbench & OCR pipeline):

```bash
uv run python -m unittest discover -s tests -v
```

---

## 📐 Architecture

```
FastMojoApp-FMA/
├── app.py                       # FastAPI entrypoint + Dioxus SPA & asset router
├── desktop.py                   # PyWebView native window host
├── launch_desktop.bat           # 1-click native desktop launcher
├── launch_web.bat               # 1-click browser web launcher
├── pyproject.toml               # uv project & dependency specification
├── uv.lock                      # Deterministic locked dependency graph
├── requirements.txt             # Fallback pip requirements list
├── backend/
│   ├── config.py                # Dynamic storage paths, workspace_config.json, safe_resolve()
│   ├── routers/
│   │   ├── cloud.py             # Cloud & CasaOS / NAS WebDAV API
│   │   ├── convert.py           # File conversion & batch ZIP endpoints
│   │   ├── media.py             # HTTP 206 byte-range streaming & media CRUD
│   │   ├── pdf.py               # PDF Workbench, Sign, Annotate, Organize, Merge, OCR endpoints
│   │   ├── system.py            # Health, storage editor & OS folder-picker endpoints
│   │   └── vault.py             # Markdown/Text vault & Keep notes endpoints
│   └── services/
│       ├── cloud.py             # WebDAV client & remote browse/import service
│       ├── converter.py         # Multi-format document, image & FFmpeg media converter
│       ├── media.py             # FFprobe / Pillow metadata inspection & range streaming
│       ├── pdf_studio.py        # ReportLab / pypdf / OCR document engine
│       ├── _win_ocr.ps1         # Local Windows WinRT OCR bridge
│       └── vault.py             # Vault tree, wikilinks, backlinks & quick notes storage
├── frontend/                    # Dioxus 0.7 Rust/WASM Frontend
│   ├── Cargo.toml
│   ├── assets/
│   │   ├── app.css              # Design system, dark/light tokens & responsive layouts
│   │   ├── anime.min.js         # Vendored Anime.js v3.2.2 (offline)
│   │   ├── motion.js            # Reduced-motion-aware choreography controller
│   │   └── logo.jpeg
│   └── src/
│       ├── api/                 # Typed reqwest/web-sys client & API models
│       ├── components/          # AppShell, SetupWizardModal, Icons, Logo, ToastViewport
│       └── pages/               # Home, Media, Convert, PdfWorkbenchPanel, PdfTools, Vault, Settings, Tutorial
├── tests/
│   ├── test_app.py              # Core FastAPI integration & security tests
│   └── test_pdf_studio.py       # End-to-end PDF Workbench, Stamp, Text, Security & OCR tests
├── uploads/                     # Media storage (default inside workspace root)
├── converted/                   # Converted documents & PDF exports
└── vault/                       # Markdown, plain-text & quick notes storage
```

---

## 🔒 Privacy & Offline Pledge

FastMojoApp (FMA) runs **100% locally on your machine**:
- No account, cloud sign-in, or external telemetry required.
- All document, image, audio/video, PDF signing, and OCR workflows execute on-device or on your explicitly configured home LAN server.
