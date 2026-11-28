# FastMojoApp ⚡ (v3.2.0)

A high-performance, local-first desktop and web productivity application featuring a **Filee-Powered Batch Converter**, **Bit-for-Bit 1.43:1 IMAX Media Studio**, **Connected Knowledge Vault**, and **Home Server & Cloud Sync** (CasaOS, NAS, Google Drive, Dropbox).

Built with a modular **FastAPI (Python 3.12)** asynchronous backend, a **Dioxus 0.6 (Rust/WASM)** frontend, and a native **PyWebView** hardware-accelerated desktop shell.

---

## 🌟 Core Workspaces & Capabilities

### 1. Universal File Converter (Filee Batch Engine)
*Inspired by [KnifeLemon/Filee](https://github.com/KnifeLemon/Filee) — 100% offline, local, and private.*
- **Multi-File Batch Queue**: Drop single or multiple files at once. Each queued file displays format badges, individual conversion target pills, and real-time status.
- **Categorized Presets Toolbar**: Filter presets by **Documents**, **Images**, **Audio & Video**, or **Data & Sheets** and apply them across the entire batch with a single click.
- **FFmpeg 8.0 Audio Extraction & GIF Engine**: Extract universal MP3, WAV, AAC, FLAC, and OGG tracks from MP4, MKV, MOV, and AVI videos, or generate 10 fps animated GIFs.
- **Spreadsheet & Data Engine**: Convert CSV tables directly into structured, styled Excel (`.xlsx`) workbooks via `xlsxwriter` or JSON arrays.
- **Custom Quality, Scaling & Bitrate Tuning**:
  - Image quality slider: 30% to 100% (default 85%).
  - Image downscaling: 100% (Original), 75%, 50%, 25% with Lanczos filtering.
  - Audio extraction bitrates: 128 kbps (Voice), 192 kbps (Standard), 320 kbps (High Fidelity).
- **1-Click Batch ZIP Export**: Download all converted files in one compressed `.zip` package.

### 2. Theatre Media Studio & Player (Lossless 1.43:1 IMAX)
- **0-Transcode Direct Local Play**: Uses `URL.createObjectURL(file)` to pass raw OS kernel file descriptors directly to dedicated GPU decoders (NVDEC / Intel QuickSync / AMD VCN). 100% bit-for-bit lossless identical to source disk file with near 0% CPU overhead.
- **1.43:1 (IMAX 70mm) Aspect Ratio**: Cycle through `Fit`, `Fill`, `1.43:1 IMAX`, `16:9`, `4:3`, and `21:9` modes with zero distortion or forced letterboxing.
- **Playlist Queue Drawer & Drag-and-Drop Reordering**: View queued media, reorder tracks with drag handles or Up/Down buttons, auto-advance `onended`, and switch between **Repeat (Off / All / One)** and **Shuffle** modes.
- **VLC / MX Subtitle Synchronization**: Real-time subtitle delay offset bar (`-500ms` to `+500ms`) and font size slider (`14px` to `36px`).
- **Cinema Hardware Audio Super-Boost**: 10-band hardware equalizer and preamp boost up to 300% without clipping distortion.

### 3. Home Server & Cloud Integrations (CasaOS, NAS, Google Drive, Dropbox)
- **Home Server & NAS (WebDAV)**: Connect directly to your local CasaOS, TrueNAS, Synology, or Nextcloud instances over LAN.
- **Remote Directory Browser**: Browse remote media folders and import movies, audio, and documents into your library with one click.
- **Cloud Sync Profiles**: Pre-configured profiles for Google Drive and Dropbox with live connection testing ("Test Ping").

### 4. Connected Knowledge Vault
- **Obsidian-Grade Personal Wiki**: Markdown note-taking with split-pane live preview and sanitized HTML rendering.
- **Bidirectional Links**: Automatic `[[wikilinks]]` parsing and backlink detection.
- **Interactive SVG Knowledge Graph**: Force-directed network diagram mapping notes, tags, and connection density.

### 5. Settings, Diagnostics & About
- **Solar Outline Icons**: High-contrast, pixel-perfect Linear outline icons.
- **Theme Engine**: Instant toggle between high-contrast Dark Mode and clean Light Mode.
- **Diagnostics Panel**: Real-time capability detection (DOCX, PDF, FFmpeg, LibreOffice, Word COM, WebDAV).
- **About FastMojoApp**: Integrated version, architecture, engine credits, and offline privacy pledge.

---

## 📁 Supported Conversion Formats

| Category | Input Formats | Target Formats |
| :--- | :--- | :--- |
| **Documents** | `PDF`, `DOCX`, `PPTX`, `PPT`, `TXT`, `MD` | `PDF`, `DOCX`, `PPTX`, `TXT`, `MD`, `HTML` |
| **Images** | `PNG`, `JPG`, `JPEG`, `WEBP`, `BMP`, `TIFF`, `GIF`, `ICO` | `WEBP`, `PNG`, `JPG`, `PDF`, `BMP`, `ICO` |
| **Media (Video)** | `MP4`, `MKV`, `MOV`, `AVI`, `WEBM` | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG`, `GIF`, `MP4`, `WEBM` |
| **Media (Audio)** | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG`, `M4A`, `WMA` | `MP3`, `WAV`, `AAC`, `FLAC`, `OGG` |
| **Data & Sheets** | `CSV`, `JSON` | `XLSX` (Excel), `JSON`, `HTML Table`, `CSV` |
| **Archives** | Any converted files | `FastMojo_Batch_Converted.zip` |

---

## 🚀 Quick Start & Launchers

### Option A: 1-Click Launchers (Recommended on Windows)
- **Native Desktop App (PyWebView)**: Double-click [`launch_desktop.bat`](file:///c:/play/3.1_Convertor/FastMojoApp/launch_desktop.bat)
- **Browser Web App (Uvicorn)**: Double-click [`launch_web.bat`](file:///c:/play/3.1_Convertor/FastMojoApp/launch_web.bat)

### Option B: Command Line

1. **Build the Dioxus WASM Frontend**:
```bash
cd frontend
..\.tools\dioxus\bin\dx.exe build --web --release
cd ..
```

2. **Start the Web Server**:
```bash
.venv\Scripts\python.exe -m uvicorn app:app --host 127.0.0.1 --port 8000
```
Open [http://127.0.0.1:8000](http://127.0.0.1:8000) in your browser.

3. **Or Launch the Native Desktop Window**:
```bash
.venv\Scripts\python.exe desktop.py
```

---

## 🧪 Testing

Run the full automated test suite (backend API, SPA fallback, path traversal guards, cloud endpoints, CSV-to-XLSX, and batch ZIP archiving):

```bash
.venv\Scripts\python.exe -m unittest discover -s tests -v
```

---

## 📐 Architecture

```
FastMojoApp/
├── app.py                       # FastAPI entrypoint + Dioxus SPA static asset router
├── desktop.py                   # PyWebView native window host (1440x900)
├── launch_desktop.bat           # 1-click native desktop launcher
├── launch_web.bat               # 1-click browser web launcher
├── backend/
│   ├── config.py                # Paths, security guards, safe_resolve()
│   ├── routers/
│   │   ├── cloud.py             # Cloud & CasaOS / NAS WebDAV API
│   │   ├── convert.py           # Filee conversion & batch ZIP endpoints
│   │   ├── media.py             # HTTP 206 partial content streaming & CRUD
│   │   ├── system.py            # Health & engine capability inspection
│   │   └── vault.py             # Markdown vault file & folder management
│   └── services/
│       ├── cloud.py             # WebDAV client & cloud configuration storage
│       ├── converter.py         # Filee multi-format batch conversion pipeline
│       ├── media.py             # Video/Audio ffprobe inspection & range streaming
│       └── vault.py             # Bidirectional wikilinks & markdown service
├── frontend/                    # Dioxus 0.6 Rust/WASM Frontend
│   ├── Cargo.toml
│   ├── src/
│   │   ├── api/                 # Typed API client, WebDAV & convert methods
│   │   ├── components/          # AppShell, Solar Outline icons, toasts, logo
│   │   └── pages/               # Home, Media Studio, Convert, Vault, Tutorial, Settings
│   └── assets/app.css           # Solar outline theme & responsive layout
├── tests/                       # Automated test suite
├── uploads/                     # Server media storage
├── converted/                   # Converted document and media storage
└── vault/                       # Markdown notes and wiki storage
```

---

## 🔒 Privacy & Offline Pledge

FastMojoApp runs **100% locally on your machine**.
- No account or cloud sign-in required.
- No analytics or telemetry sent over the internet.
- Files uploaded to the converter or media studio never leave your local host or designated home server.
