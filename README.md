# FastMojoApp (FMA) ⚡ v0.9.83

[![Version](https://img.shields.io/badge/Version-v0.9.83-6366f1?style=for-the-badge)](https://github.com/Jayanth0721/FastMojoApp-FMA/releases/tag/v0.9.83-media-info-sheet)
[![GitHub Downloads](https://img.shields.io/github/downloads/Jayanth0721/FastMojoApp-FMA/total?style=for-the-badge&color=2563eb&label=Downloads)](https://github.com/Jayanth0721/FastMojoApp-FMA/releases)
[![GitHub Release](https://img.shields.io/github/v/release/Jayanth0721/FastMojoApp-FMA?style=for-the-badge&color=0ea5e9)](https://github.com/Jayanth0721/FastMojoApp-FMA/releases)
[![GitHub Stars](https://img.shields.io/github/stars/Jayanth0721/FastMojoApp-FMA?style=for-the-badge&color=f59e0b)](https://github.com/Jayanth0721/FastMojoApp-FMA/stargazers)
[![License: AGPL-3.0](https://img.shields.io/badge/License-AGPL--3.0-blue?style=for-the-badge)](LICENSE)
[![Build & Release](https://github.com/Jayanth0721/FastMojoApp-FMA/actions/workflows/release.yml/badge.svg)](https://github.com/Jayanth0721/FastMojoApp-FMA/actions/workflows/release.yml)

> **Formerly `3in1.py` → `Streamlit_Page-3.1` → `FastMojoApp (FMA)`** (`FastMojoApp-FMA` on GitHub)

**Your offline files, media, and PDF studio — one app, zero cloud, zero ads.**

Browse device storage, SD card, PC drives, and CasaOS; view photos/GIFs and play local video/audio with full controls; and read PDF, DOCX, XLSX, PPTX, and CSV files, convert, sign, and OCR offline. Built with **Rust / Dioxus 0.7**, **FastAPI (Python 3.12)**, native **Android `core-rs` + PDFium**, and **FFmpeg**.

---

## ⬇️ Quick Download

| Platform | Direct Download | How to Launch |
| :--- | :--- | :--- |
| **Windows (Installer)** | [FastMojoApp-Setup.exe](https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest/download/FastMojoApp-Setup.exe) | Run installer → launch **FastMojoApp** from Start Menu / Desktop |
| **Windows (Portable ZIP)** | [FastMojoApp-Windows-x64.zip](https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest/download/FastMojoApp-Windows-x64.zip) | Unzip → run `FastMojoApp.exe` |
| **Windows Rust Core Beta (Installer / ZIP)** | [FastMojoApp-Setup-Rust-Beta.exe](https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest/download/FastMojoApp-Setup-Rust-Beta.exe) · [ZIP](https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest/download/FastMojoApp-Windows-x64-Rust-Beta.zip) | Native `core-rs` + `wry` shell (no Python runtime required) |
| **Winget (Windows Package Manager)** | `winget install Jayanth0721.FastMojoApp` | Installs & upgrades directly from Windows Terminal / PowerShell |
| **Android APK (`arm64-v8a`)** | [FastMojoApp-Android-arm64.apk](https://github.com/Jayanth0721/FastMojoApp-FMA/releases/latest/download/FastMojoApp-Android-arm64.apk) | Allow installs from browser/files → tap to install (100% offline Rust + PDFium, signed with permanent release key) |
| **Android Auto-Updates (Obtainium)** | `https://github.com/Jayanth0721/FastMojoApp-FMA` | Add repo URL in [Obtainium](https://github.com/ImranR98/Obtainium) for automatic in-place updates |
| **All Releases** | [GitHub Releases](https://github.com/Jayanth0721/FastMojoApp-FMA/releases) | Browse older versions & release notes |
| **Web / Home LAN Server** | FastAPI + Dioxus WASM | Run `launch_web.bat` (or `uv run uvicorn app:app --host 0.0.0.0 --port 8000`) |
| **iOS / Other Mobile** | Responsive Web / LAN App | Open `http://<your-PC-IP>:8000` in mobile browser → **Add to Home Screen** |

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
- **Format Converter & Radial Format Wheel**: Drop or upload single/batch files to pop open an animated **Radial Format Wheel** around your file (`1-click Auto-Convert` supported):
  - **Documents & E-Books**: `PDF → DOCX / PPTX / TXT`, `DOCX / PPTX / TXT / MD → PDF`, `MD / EPUB / RTF → HTML`, plus universal `ZIP` / `TAR.GZ` packaging
  - **Images & Animations**: `PNG ↔ JPG/JPEG/WEBP/BMP/TIFF/GIF/APNG/ICO/PDF` with quality & Lanczos scaling
  - **Structured Data & Sheets**: `JSON ↔ JSONL/NDJSON ↔ YAML ↔ TOML ↔ XML ↔ CSV ↔ XLSX`
  - **Video & Audio**: `MP4`, `WEBM`, `MOV`, `MKV`, `AVI`, `GIF`, `APNG`, `MP3`, `M4A`, `WAV`, `AAC`, `FLAC`, `OGG`, `OPUS`, `AC3`, `EAC3`, `MP4A` with bitrate controls
  - **Archives**: Built-in `ZIP`, `TAR`, `TAR.GZ`, `TAR.BZ2`, `TAR.XZ`, plus `7Z`/`RAR` extraction & 1-click Batch ZIP export
  - **Subtitles**: Cross-convert `SRT ↔ VTT ↔ ASS ↔ SSA ↔ SMI/SAMI ↔ LRC`
- **Standalone PDF Studio** *(separated from Convert)*: Load a PDF once and work across all modes without re-uploading — edits reload live inside **PDF Studio**:
  - **Cards & Organize**: Visual page cards with Undo/Redo, rotate (`+90°`), duplicate, reverse, reorder, remove, and export.
  - **Sign & Text**: Interactive HTML5 canvas **E-Signature Pad** (black/blue/red ink + timestamp caption), transparent **Image/Logo Stamp**, and **Insert / Whiteout-Replace Text**.
  - **Markup & Redact**: Visual highlights, redaction blackouts, sticky notes, and stamp badges.
  - **Merge, Page # & Watermark**: Combine multiple PDFs, apply `Page {n} of {total}` templates, or add diagonal watermarks.
  - **Offline OCR**: Local on-device OCR extraction (`Windows WinRT` / `.TXT`, `.DOCX`, Searchable `.PDF`).
  - **Reader, AES-256 Security, Metadata & Split ZIP**: Built-in live PDF reader, password lock/unlock, metadata editing, and chunked ZIP export.
- **Scan & Image → PDF**: Combine multiple photos or document scans into a clean PDF with optional B&W/contrast enhancement.
- **Compress (Images & PDF)**: Dedicated offline compressor (`/compress`) for `JPG`, `PNG`, `WebP`, `HEIC`, and `PDF` with quality presets (`Print` / `Balanced` / `Smallest` / `Max Quality`), optional target-size limits (`< 500 KB`, `< 1 MB`, `< 5 MB`), max-width resizing, and live before/after size delta.
- **CleanUP (Space Analyzer)**: Inspect folder sizes, large files, duplicate files (size + partial hash), and leftover artifacts directly on device.

### 2. Media Theatre & Photo Viewer
- **Quick Share Drop-Zone**: Drag/drop files anywhere in File Manager, use the header **Quick Share** picker, or select files and tap **Quick Share** to stage them into a LAN Wi-Fi Transfer session and open an instant QR/PIN download card (local-only, up to 25 files, 512 MiB upload bound).
- **Zero-Upload Direct Play & Wireless Cast (No Auth)**: Streams local files straight from disk via `URL.createObjectURL` or server media via HTTP `206 Partial Content` byte-ranges (`0 GB` ISP internet used over home Wi-Fi). Open **Cast** in the video player for Chrome/Edge wireless TV casting (`RemotePlayback`) or an open `/watch/<file>` LAN QR link for phones/Smart TVs.
- **Movie Party (5-Min QR / OTP Synced Watch Party + Projector Mode)**: Start a synchronized host-controlled **Movie Party** (`/party/<code>`) with a switchable **5-minute expiring QR Code or 6-digit OTP**, one-tap sharing via **WhatsApp**, **Telegram**, and **Arattai** (OS Share Sheet / invite copy), locked stream-only guest view (host owns Play/Pause/Seek; guests adjust local device volume + local pause and click YouTube-style **`● LIVE`** / **`-MM:SS`** catch-up), and **Projector Mode** (dims/mutes the host PC locally and keeps Windows awake until **Stop Streaming** is clicked).
- **Unified Lost at Sea Error & Offline Experience**: Interactive Pure-Rust (`Dioxus WASM` + HTML5 offline fallback) **Lost at Sea** ocean/ice physics page displayed on `/404`, server disconnection, expired/stopped Movie Party links, or failed media streams.
- **Theatre Video Player & Built-in File Manager**: Browse device folders & cards from the dedicated **Files** view (with Trash **Quick Look** preview and auto-loading gallery scroll), click & drag timeline scrubbing with customizable seekbar themes (**Circle**, **Vertical Bar**, **F1 Car + Road**, **Bus**, or **Custom Photo/Sticker**), **Audio Track Dropdown** (`DTS`, `Dolby Atmos / E-AC3`, `AC3 5.1`, `TrueHD`, `AAC`, `FLAC`, `OPUS`, `Disable`, with stereo AAC `?downmix=1` parity), **Built-in Subtitle Track Switcher**, **Graphical Aspect Ratio Comparison View** (`Fit`, `Fill`, `1.43:1 IMAX`, `1.90:1 IMAX`, `16:9`, `4:3`, `21:9`, `2.39:1 Scope`), centered rounded-box transport controls, categorized toolbar (`Audio & Subs`, `Playback`, `View`, `Tools`), HW/HW+/SW modes, Web Audio 5-band Equalizer + volume boost, lip-sync & subtitle offset/styling, screenshot capture, lossless FFmpeg clip trim, and kid Screen Lock.
- **Windows 11–Style Photo Viewer**: Zoom, rotate, flip, vivid/mono/warm filters, slideshow, direct **Delete** inside the viewer, **Info (`i`) Drawer** (quick actions, inline file rename, formatted date/time, pixel dimensions, DPI/bit depth, copyable folder location), and **Share** dialog (Nearby/System Share, Copy Link, Copy Image bitmap, Email, New Tab, Download, send to File Studio).

### 3. Knowledge Vault & Keep Quick Notes
- **Dual Mode Workspace**: Full folder tree supporting both **Markdown (`.md`)** and **Plain Text (`.txt`)** files with live split preview.
- **Quick Notes Board**: Google Keep–style pinned & color-tagged cards with instant export to `.txt`.
- **Wikilinks & Interactive SVG Graph**: Automatic `[[wikilink]]` resolution, backlinks, and Anime.js stroke-drawn SVG Knowledge Graph.

### 4. Workspace Setup Wizard, Custom Storage & UI Shell
- **Installer-Style Setup Wizard**: On first launch (or anytime from Settings), pick a custom destination folder via native OS folder browser, configure local module permissions, and auto-create `uploads/`, `converted/`, and `vault/`.
- **Edit Storage Directories Live**: Change `Workspace Root`, `Uploads`, `Converted`, or `Vault` paths right inside **Settings** without restarting.
- **LAN Privacy Lock**: When launched on Windows Desktop (`desktop.py`), remote Wi-Fi guests can access only shared Wireless Cast & Movie Party streams while Vault, Converter, and Settings stay locked to localhost unless **Full LAN** is toggled on in Settings.
- **Shell & Motion**: Fixed full-height sidebar navigation with collapse-to-fullscreen workspace expansion, unified top bar & `⋮` overflow menus, dedicated Settings gear & menu-bar Refresh, `Inter` + `Plus Jakarta Sans` typography, Light / Dark / Glass themes, `Ctrl+K` Command Palette, and GPU-composited **Anime.js** choreography (`prefers-reduced-motion` aware).
- **Privacy Policy**: Zero cloud servers, zero telemetry, zero ads — see [PRIVACY.md](PRIVACY.md).

### 5. Cloud & Home Server / NAS Integrations
- Connect **CasaOS**, **TrueNAS**, **WebDAV**, or pre-configured **Google Drive** / **Dropbox** profiles, inspect status pings, and browse/import media cleanly over LAN.

---

## 📁 Supported Conversion Formats

| Category | Input Formats | Target Formats |
| :--- | :--- | :--- |
| **Documents** | `PDF`, `DOCX`, `PPTX` *(OOXML)*, `TXT`, `MD`, `EPUB`, `RTF` | `PDF`, `DOCX`, `PPTX`, `TXT`, `MD`, `HTML` *(from `MD`/`EPUB`/`RTF`)* + `ZIP` / `TAR.GZ` |
| **Images** | `PNG`, `JPG`, `JPEG`, `WEBP`, `BMP`, `TIFF`, `GIF`, `APNG`, `ICO` | `JPG`, `PNG`, `WEBP`, `PDF`, `BMP`, `ICO` (`MP4`/`APNG` from `GIF`) + `ZIP` / `TAR.GZ` |
| **Media (Video)** | `MP4`, `MKV`, `MOV`, `AVI`, `WEBM` | Other video formats, `GIF`, `APNG`, `MP3`, `M4A`, `WAV`, `AAC`, `FLAC`, `OGG`, `MP4A` + `ZIP` / `TAR.GZ` |
| **Media (Audio)** | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG`, `M4A`, `MP4A` | Other audio formats + `ZIP` / `TAR.GZ` |
| **Data & Sheets** | `CSV`, `XLSX`, `JSON`, `JSONL`/`NDJSON`, `YAML`/`YML`, `TOML`, `XML` | Cross-convert across formats + `HTML` *(from `CSV`/`XLSX`)*, `TXT` *(pretty JSON from structured data)*, `ZIP` / `TAR.GZ` |
| **Archives** | `ZIP`, `TAR`, `TAR.GZ`/`TGZ`, `TAR.BZ2`/`TBZ2`, `TAR.XZ`/`TXZ`, `7Z`, `RAR` | Cross-convert between `ZIP`, `TAR`, `TAR.GZ`, `TAR.BZ2`, `TAR.XZ` |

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
│       ├── party.py             # Movie Party, auth-free LAN Cast & Windows Projector keep-awake
│       ├── qr_svg.py            # Zero-dependency ISO QR Code SVG generator
│       ├── pdf_studio.py        # ReportLab / pypdf / OCR document engine
│       ├── _win_ocr.ps1         # Local Windows WinRT OCR bridge
│       └── vault.py             # Vault tree, wikilinks, backlinks & quick notes storage
├── frontend/                    # Dioxus 0.7 Rust/WASM Frontend
│   ├── Cargo.toml
│   ├── assets/
│   │   ├── app.css              # Design system, dark/light/flux tokens & responsive layouts
│   │   ├── anime.min.js         # Vendored Anime.js v3.2.2 (offline)
│   │   ├── motion.js            # Reduced-motion-aware choreography controller
│   │   ├── offline.html         # Full-screen standalone Lost at Sea fallback
│   │   ├── lost_at_sea.js       # Canvas2D physics engine for offline fallback
│   │   ├── sw.js                # Service Worker cache
│   │   └── logo.jpeg
│   └── src/
│       ├── api/                 # Typed reqwest/web-sys client & API models
│       ├── components/          # AppShell, SetupWizardModal, Icons, Logo, ToastViewport
│       └── pages/               # Home, Media, WatchStream, MoviePartyView, Convert, PdfWorkbenchPanel, PdfTools, Vault, Settings, Tutorial, NotFound (LostAtSeaView)
├── tests/
│   ├── test_app.py              # Core FastAPI integration & security tests
│   └── test_pdf_studio.py       # End-to-end PDF Workbench, Stamp, Text, Security & OCR tests
├── uploads/                     # Media storage (default inside workspace root)
├── converted/                   # Converted documents & PDF exports
└── vault/                       # Markdown, plain-text & quick notes storage
```

---

## 💻 Platform Software & Downloads

### Desktop & Mobile Targets
- **Windows (`.exe` Standalone — No Terminal)**:
  - Run `powershell -ExecutionPolicy Bypass -File build_windows_exe.ps1` to generate `dist\FastMojoApp\FastMojoApp.exe` with custom icon, bundled `ffmpeg.exe`/`ffprobe.exe`, and embedded Dioxus WASM UI.
  - Alternatively, use `launch_desktop.bat` (`uv run python desktop.py`).
- **Linux / macOS (Source / `.sh`)**:
  - Install Python 3.12+ & `uv` (`https://docs.astral.sh/uv/`), then run:
    ```bash
    uv sync && uv run uvicorn app:app --host 127.0.0.1 --port 8000
    ```
- **Android / iOS**:
  - Connects cleanly as a **Web / LAN Companion** to your PC server (`--host 0.0.0.0 --port 8000`) so heavy FFmpeg, PyMuPDF, and OCR jobs run on your PC without draining phone battery or storage.

### Optional Companion Software (For Extra Formats & AI)
| Tool | Purpose | Download |
| :--- | :--- | :--- |
| **FFmpeg & FFprobe** | Video/audio conversion, lossless clip trim, multi-audio track switching | [ffmpeg.org/download](https://ffmpeg.org/download.html) |
| **LibreOffice** | High-fidelity `DOCX / PPTX → PDF` conversion (optional on Windows if MS Office is absent) | [libreoffice.org](https://www.libreoffice.org/download/download-libreoffice/) |
| **Tesseract OCR** | Cross-platform OCR fallback (Windows already uses built-in WinRT OCR) | [github.com/tesseract-ocr](https://github.com/tesseract-ocr/tesseract) |
| **Ollama** | Optional local AI RAG chat inside Knowledge Vault | [ollama.com/download](https://ollama.com/download) |

---

## 🖥️📱 Multiplatform Feature Support Matrix

| Feature | Windows | Linux / macOS | Android | Web / LAN |
| :--- | :--- | :--- | :--- | :--- |
| **File Manager & Converter** | ✅ Full | ✅ Full | ✅ Via Web/LAN | ✅ Browser |
| **PDF Studio** (Merge/Split/Sign/OCR/Annotate) | ✅ Full | ✅ Full | ✅ Via Web/LAN | ✅ Browser |
| **Compress** (Images `JPG/PNG/WebP/HEIC` & PDF) | ✅ Full | ✅ Full | ✅ Via Web/LAN | ✅ Browser |
| **CleanUP** (Space Analyzer / duplicates / leftovers) | ✅ Full | ✅ Full | ⚠️ Limited (no root) | ✅ Via Web/LAN |
| **AC3 / EAC3 / OPUS audio** | ✅ Full (FFmpeg) | ✅ Full (FFmpeg) | ⚠️ MediaCodec dependent | ✅ Browser (web codecs) |
| **Media Theatre / Video Player** | ✅ Full | ✅ Full | ✅ ExoPlayer native | ✅ HTML5 video |
| **Privacy** (Zero cloud, local-only) | ✅ All platforms | ✅ All platforms | ✅ All platforms | ✅ All platforms |
| **Movie Party & Wireless Cast** | ✅ Full | ✅ Full | ✅ Via Web/LAN | ✅ Browser |
| **Knowledge Vault** (Markdown notes + graph) | ✅ Full | ✅ Full | ✅ Via Web/LAN | ✅ Browser |

Legend: ✅ Native support · ⚠️ Platform-dependent · **(Via Web/LAN)** = accessible from mobile/tablet through your PC server (`--host 0.0.0.0 --port 8000`).

Cross-platform notes:
- **Compress** runs fully offline via `/compress` — quality presets (`Print` / `Balanced` / `Smallest` / `Max Quality`), optional target-size limits, max-width resize, and live before/after delta on every platform the server runs on.
- **CleanUP** Space Analyzer inspects folder sizes, large files, and duplicates (size + partial hash). Windows includes a read-only leftover-scan preview; Android is scoped to app-accessible storage (no root, no other-app `/data/data/*` caches).
- **PDF Studio** is separated from Convert — load a PDF once and work across Merge/Split/Sign/OCR/Annotate without re-uploading, live inside PDF Studio on Windows/Linux/macOS, reachable from Android/Web over LAN.
- **AC3 / OPUS / EAC3** audio has full parity on desktop via FFmpeg (`AUDIO_EXTENSIONS`, `?downmix=1` stereo AAC remux). On Android, native ExoPlayer relies on device `MediaCodec` (no bundled FFmpeg decoder extension).
- **Privacy** is uniform across all platforms — zero cloud servers, zero telemetry, zero ads. See [PRIVACY.md](PRIVACY.md) for the full policy.

---

## 📺 Wireless TV Cast, Movie Party & Projector Mode Guide

### Option A — Normal Wireless Streaming (Zero Auth, 0 GB Internet on Wi-Fi)
1. Open any server video in **Media Library** and click **Cast** inside the player toolbar.
2. Either click **Wireless Nearby TV Picker** (`RemotePlayback` / Chromecast) or scan/open the zero-auth `http://<PC-IP>:8000/watch/<filename>` link in your Android TV browser (**TV Bro** / **BrowseHere**) or phone.
3. Streaming stays 100% inside your home Wi-Fi router (`0 GB` ISP broadband data used).

### Option B — Movie Party (5-Min QR / OTP + YouTube-Style LIVE Sync + Projector Mode)
1. Click **Movie Party** in the video player, pick **QR Code** or **6-Digit OTP** (each join ticket stays valid for **5 minutes**), and optionally turn on **Projector Mode** so Windows stays awake silently while your local screen/audio dims.
2. Share the party invite directly via **WhatsApp**, **Telegram**, **Arattai** (OS share sheet / clipboard), or **Copy Invite**.
3. Guests open the stream-only `/party/<code>` player (Vault, Convert, and Settings remain hidden). Only the **Host** controls Play, Pause, and Seek; guests control their own device volume (plus optional local break pause) and click **`○ -MM:SS · LIVE`** anytime to snap straight back to the host's live timestamp. Click **Stop Streaming** to end the party and restore Windows sleep settings.

### Option C — Full Screen Casting from Laptop or Mobile
- **Windows Laptop**: Press **`Win + K`** for Miracast, or Chrome/Edge **`⋮ -> Cast…`**.
- **Android Mobile**: Swipe Quick Settings -> **Cast / Smart View**, or cast from Chrome.

---

## ⭐ Like FastMojoApp? Give It a Star!

If you find FastMojoApp useful:
- **In-App Rating**: Open **Settings → Rate & Support FastMojoApp** to leave a local `1–5 ★` rating anytime.
- **Star on GitHub**: Click **⭐ Star** at the top-right of [github.com/Jayanth0721/FastMojoApp-FMA](https://github.com/Jayanth0721/FastMojoApp-FMA).
- **Don't have a GitHub account yet?**
  1. Create a free account in ~1 minute at [github.com/signup](https://github.com/signup).
  2. Visit [FastMojoApp-FMA](https://github.com/Jayanth0721/FastMojoApp-FMA) and click **⭐ Star**.

---

## 🔒 Privacy, Verification & Security

FastMojoApp (FMA) runs **100% locally on your machine**:
- No account, cloud sign-in, or external telemetry required.
- All document, image, audio/video, PDF signing, and OCR workflows execute on-device or on your explicitly configured home LAN server.
- Verify any release asset using **`SHA256SUMS.txt`** or GitHub Artifact Attestations:
  ```bash
  gh attestation verify FastMojoApp-Setup.exe -R Jayanth0721/FastMojoApp-FMA
  ```
- Report security issues privately per [SECURITY.md](SECURITY.md).
- Free Windows code signing support prepared for [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org) (see [SECURITY.md](SECURITY.md) for signing policy & team roles).

---

## 🤝 Contributing & Changelog

- Contributions welcome! Read [CONTRIBUTING.md](CONTRIBUTING.md) for local build/test setup and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for community guidelines.
- Full release history lives in [CHANGELOG.md](CHANGELOG.md).

---

## 📄 License

FastMojoApp is licensed under the **GNU Affero General Public License v3.0 (AGPL-3.0)**. See [LICENSE](LICENSE) for the full text and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party component notices (including PyMuPDF, FFmpeg, PDFium, Rust/Python libraries, and Google ML Kit).

Corresponding source code (including LAN / Movie Party server components under AGPL-3.0 §13) is available at [github.com/Jayanth0721/FastMojoApp-FMA](https://github.com/Jayanth0721/FastMojoApp-FMA).
