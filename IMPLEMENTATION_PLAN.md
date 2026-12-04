# FastMojoApp – Feature Implementation Plan

**Status:** Phases 1–4 Completed  
**Last Updated:** 2026-12-01

---

## Prioritized Backlog & Execution Status (2026-12-01)

> All 4 planned phases are now implemented and verified across the FastAPI backend and Dioxus WASM frontend.

### Execution Phases Completed
1. **[x] Phase 1 — Interactive Canvas Drag-to-Draw Selection Boxes (`pdf_workbench.rs`)**:
   - Press, drag, and release directly on `#acrobat-page-sheet` / `#acrobat-form-sheet` to draw exact `(x_pct, y_pct, w_pct, h_pct)` boxes for **Redact**, **Highlight**, **Comments**, **Stamps**, and **Form Fields**.
   - Unified **Convert ↔ Media / Vault Handoff** (`convert.rs`, `media.rs`, `vault.rs`): open converted media directly in the 1.43:1 Media Theatre and save exported OCR `.txt`/`.md` outputs straight into **Knowledge Vault**.
2. **[x] Phase 2 — Async Conversion Queue & Lossless Media Trim (`backend/`, `convert.rs`, `media.rs`)**:
   - Non-blocking background job queue (`/api/convert/jobs`) with live polling and cancel support.
   - Lossless Media Trim Cut (`/api/media/trim`) with In/Out markers and `ffmpeg -c copy` export.
3. **[x] Phase 3 — Digital Certificate Signing, PDF/A Standards & Guided Pipelines (`backend/services/pdf_studio.py`, `pdf_workbench.rs`)**:
   - PKCS#12/X.509 certificate signing (`/api/pdf/cert/sign`), PDF/A standards validation & conversion (`/api/pdf/standards`), and one-click **Guided Pipelines** (`/api/pdf/guided-pipeline`).
4. **[x] Phase 4 — Vault Content Search, Pre-Overwrite Snapshots & Repo Housekeeping (`backend/services/vault.py`, `shell.rs`, `vault.rs`)**:
   - Global `Ctrl+K` Command Palette Vault content search (`/api/vault/search`) with direct note jump.
   - Automatic pre-overwrite `.bak` backup snapshots (up to 10 revisions per note) with `/api/vault/snapshots` + `/api/vault/snapshots/restore` and a 1-click **History** modal in the Vault editor.
   - Repaired `.venv` via `uv sync --python 3.12` and committed/pushed clean workspace changes.
5. **[x] Phase 5 — Headless PDF CLI + Zero-Bloat Vault & App Stretch Pack (`backend/pdf_cli.py`, `storage_db.py`, `vault_extras.py`)**:
   - Headless CLI & JSON automation schema (`python -m backend.pdf_cli`).
   - Vault frontmatter/inline tag cloud & filtering, idempotent Daily Notes (`/api/vault/daily`), built-in Templates (`/api/vault/templates`), self-contained HTML & PyMuPDF PDF Export (`/api/vault/export`), Markdown / Notion ZIP / Evernote ENEX Import (`/api/vault/import`), and optional Local Ollama RAG (`/api/vault/ai/ask`).
   - SQLite-persisted `/api/settings`, SSE `/api/events`, and one-click `/api/backup/export` full workspace ZIP.

---

## Project Overview

FastMojoApp is a local-first, cross-platform "3-in-1" toolkit combining:
- **Media Player** – Video, audio, and image playback with library management
- **File Converter** – Document, media, and PDF conversion with batch processing
- **Knowledge Vault** – Obsidian-like Markdown notes with search, tags, and graph view

**Architecture:** FastAPI (Python) backend + Dioxus (Rust/WASM) frontend. Desktop via WebView2/WRY, web via WASM.

---

## Current State (as of 2026-11-27)

### ✅ Completed
- [x] Project analysis and architecture documentation
- [x] Rust toolchain installation (stable-x86_64-pc-windows-msvc, minimal profile)
- [x] Dioxus 0.7.10 CLI installed locally (`.tools/dioxus`)
- [x] Web release build verified (`dx build --web --release`)
- [x] Native Windows MSVC release build verified (`dx build --release`)
- [x] Dioxus project structure (`frontend/`)
- [x] Rust UI components:
  - `App` with routing and theme context
  - `AppShell` with responsive navigation, theme toggle, mobile drawer
  - `Home` page with hero, feature cards, principles
  - Workspace pages: Media, Convert, Vault, Settings
  - 3D animated logo component (`Logo`)
- [x] Full responsive stylesheet (`frontend/assets/app.css`) with:
  - Light/dark theme via CSS custom properties
  - 3D logo animation (cube rotation + orbit rings)
  - Modern component library (cards, buttons, segmented controls, chips)
  - Mobile-first responsive breakpoints
  - Reduced-motion support

### 🔄 In Progress
- [ ] Integration with existing FastAPI backend (`/api/*` endpoints)
- [ ] Static asset serving and SPA fallback configuration

### ⏳ Pending – Phase 1: Foundation
- [x] `.gitignore` for project
- [x] Frontend README with build/run instructions
- [x] API client layer in Dioxus (type-safe requests to FastAPI)
- [x] Shared type definitions (Pydantic ↔ Serde)
- [ ] Health check and connection status indicator

### ⏳ Pending – Phase 2: Media Workspace
- [ ] Media library grid/list with virtualized rendering
- [ ] Upload via drag-drop and file picker
- [ ] Playback controls (seek, volume, fullscreen, keyboard shortcuts)
- [ ] Playlist CRUD and continuous playback queue
- [ ] Subtitle support (SRT → WebVTT, track selection)
- [ ] Audio metadata (ID3/FLAC) editor with album art
- [ ] Favorites, recents, fast search/filter

### ⏳ Pending – Phase 3: Converter Workspace
- [ ] Shared upload queue with per-file progress
- [ ] Background job system (SQLite + worker pool)
- [ ] Document: PDF ↔ DOCX (existing)
- [ ] Images: JPG/PNG/WebP with EXIF/orientation handling
- [ ] Audio: MP3 ↔ WAV (FFmpeg)
- [ ] Video: MP4 ↔ MKV (stream-copy when possible)
- [ ] PDF tools: merge, split, compress (Ghostscript), watermark
- [ ] OCR: Tesseract via PyMuPDF, per-page progress, save to vault

### ⏳ Pending – Phase 4: Vault Workspace
- [ ] Markdown editor with live preview (split mode)
- [ ] Wikilink `[[...]]` support and backlinks panel
- [ ] Command palette (Ctrl+P) with fuzzy search
- [ ] Full-text search (SQLite FTS5)
- [ ] Tag system (frontmatter `tags: []`, tag cloud, filter)
- [ ] Daily notes / journal (idempotent open, prev/next)
- [ ] Templates (built-in + user, placeholder substitution)
- [ ] Version history (optimistic concurrency, diff, restore)
- [ ] Export: HTML (self-contained) and PDF (Playwright)
- [ ] Import: Markdown folders, Notion ZIP, Evernote ENEX

### ⏳ Pending – Phase 5: General / App
- [ ] Settings persistence (SQLite `settings` table)
- [ ] File watcher (Watchdog) with SSE live updates
- [ ] Backup/export: full app ZIP + Markdown bundle
- [ ] AI integration (local Ollama): summarize, title, chat with vault (RAG)
- [ ] Voice notes: MediaRecorder + faster-whisper transcription
- [ ] Mobile-responsive polish (touch targets, drawer, safe areas)

---

## Technical Decisions

| Area | Decision |
|------|----------|
| Backend | FastAPI + Uvicorn (unchanged) |
| Frontend | Dioxus 0.7.10 (CSR), Tailwind-free custom CSS |
| Desktop | WRY / WebView2 (Windows), WebKitGTK (Linux), WebKit (macOS) |
| Database | SQLite for metadata, search, jobs, settings, versions |
| File Storage | `uploads/` and `vault/` remain canonical; DB stores derived data |
| Search | SQLite FTS5 virtual table, rebuilt on write/import |
| Jobs | Local thread pool + SQLite persistence; no Celery/Redis |
| AI | Optional, local-only via Ollama; RAG uses FTS5 + embeddings |
| Transcription | faster-whisper (CTranslate2), CPU int8 default |
| Packaging | `dx bundle` (desktop), static WASM + Python sidecar |

### Backend Direction and Distribution Size

**Recommendation:** Keep FastAPI as the compatibility backend while the Dioxus UI reaches parity; do not start an all-Rust rewrite now. If a Rust backend is pursued later, use a shared application-core library called directly by Dioxus Desktop and exposed through Axum for browser clients. Port vault and media services first, then conversions, and retain FastAPI for differential testing during the transition.

A completed all-Rust desktop package should usually avoid more shipped space because it can remove the Python runtime, FastAPI/Uvicorn, PyWebView, and their packages. Rust itself does not guarantee a smaller executable, and shipping both backends during migration will increase the footprint. FFprobe/FFmpeg, LibreOffice, Ghostscript, Tesseract, the OS WebView, and user media remain external or shared costs regardless of backend language. Compare actual release installers before claiming a numeric saving.

The current conversion behavior also needs an explicit compatibility decision: PDF to DOCX uses Python text extraction and DOCX generation, while DOCX to PDF delegates to LibreOffice or Word. A Rust port can replace the former with Rust crates but should initially keep the latter as a subprocess integration.

---

## Build & Run Instructions

### Prerequisites
- Rust stable (MSVC on Windows) – installed
- Python 3.12+ with `uv` or `venv`
- Visual Studio 2022 Build Tools with C++ workload
- FFmpeg, LibreOffice, Tesseract, Ghostscript (for converter features)

### Frontend (Dioxus 0.7.10)
```bash
cd FastMojoApp/frontend

# Install Dioxus CLI (one-time)
CARGO_TARGET_DIR="../.build/cargo-target" cargo install dioxus-cli --version 0.7.10 --locked --root "../.tools/dioxus"

# Development server (web)
../.tools/dioxus/bin/dx serve --web

# Development server (desktop)
../.tools/dioxus/bin/dx serve --desktop

# Production build (default Cargo feature = desktop)
../.tools/dioxus/bin/dx build --release
# -> frontend/target/dx/fastmojo-ui/release/windows/app/fastmojo-ui.exe

# Production web build
../.tools/dioxus/bin/dx build --web --release
# -> frontend/target/dx/fastmojo-ui/release/web/public/
```

Verified on 2026-11-27 with `stable-x86_64-pc-windows-msvc` and `dx 0.7.10`. Do not set a `[build] target` override in `frontend/.cargo/config.toml`; Dioxus chooses WASM for web and the host MSVC toolchain for native builds. The current release builds emit pre-existing unused-API warnings from `frontend/src/api/`; these are intentionally left for the workspace-wiring work.

### Backend (FastAPI)
```bash
cd FastMojoApp
python -m venv .venv
.venv/Scripts/activate
pip install -r requirements.txt
uvicorn app:app --host 127.0.0.1 --port 8000
```

### Desktop (combined)
The desktop wrapper will be migrated from `desktop.py` to Dioxus native. For now, run both:
1. Terminal 1: `uvicorn app:app --port 8000`
2. Terminal 2: `dx serve --desktop` (no dev proxy; use an absolute API base URL for native data calls)

---

## API Contract (Planned)

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/api/health` | GET | Service health + feature flags |
| `/api/media/list` | GET | Paginated, filterable media index |
| `/api/media/upload` | POST | Multipart upload, returns job ID |
| `/api/media/{id}` | GET/DELETE/PATCH | Media item CRUD |
| `/api/playlists` | GET/POST | Playlist CRUD |
| `/api/playlists/{id}/items` | GET/POST/PATCH/DELETE | Playlist items |
| `/api/media/{id}/subtitles` | GET/POST | Subtitle upload/serve (WebVTT) |
| `/api/media/{id}/metadata` | GET/PATCH | ID3/FLAC tags + album art |
| `/api/convert/jobs` | POST | Create batch conversion job |
| `/api/convert/jobs/{id}` | GET | Job status + results |
| `/api/vault/tree` | GET | Note/folder tree (metadata only) |
| `/api/vault/notes/{id}` | GET/PATCH/DELETE | Note CRUD |
| `/api/vault/search` | GET | FTS5 full-text search |
| `/api/vault/tags` | GET/POST/PATCH/DELETE | Tag management |
| `/api/vault/templates` | GET/POST | Template CRUD |
| `/api/vault/notes/{id}/versions` | GET/POST | Version history |
| `/api/vault/import` | POST | Multi-format import job |
| `/api/vault/export` | POST | HTML/PDF/ZIP export job |
| `/api/settings` | GET/PATCH | App settings |
| `/api/events` | GET (SSE) | Live file watcher updates |

---

## Acceptance Criteria for v1.0 (Dioxus UI Parity)

- [ ] All three workspaces accessible and visually complete
- [ ] Media playback works for video/audio/images
- [ ] File conversion queue processes batch jobs
- [ ] Vault editor saves, searches, links, and versions notes
- [ ] Settings persist and apply (theme, autosave, paths)
- [ ] Desktop build launches as native window on Windows
- [ ] Web build loads and functions in browser
- [ ] No console errors or unhandled promise rejections
- [ ] Lighthouse: Performance ≥ 90, Accessibility ≥ 95, Best Practices ≥ 90

---

## Risk Mitigation

| Risk | Mitigation |
|------|------------|
| Dioxus 0.7 API churn | Pin exact version; use `FileData` instead of the removed `FileEngine` |
| WASM bundle size | `--release` + `wasm-opt`; lazy-load workspace chunks |
| MSVC linker issues on CI | Use `cross` or GitHub Actions `windows-latest` with VS Build Tools |
| Python sidecar distribution | `pyoxidizer` or `PyInstaller` for single-file backend |
| Large media files in WASM | Stream via backend range requests; never load fully in WASM |
| Mobile WebView limitations | Progressive enhancement; core features desktop-first |

---

## Next Immediate Steps

1. **Wire the existing API client** into the Media and Vault workspace pages
2. **Set an absolute API base URL** for the desktop build (web uses the `Dioxus.toml` proxy)
3. **Implement Media library** as the first full workspace
4. **Add SSE event listener** for live updates
5. **Add connection/health status** using the existing `HealthResponse` type