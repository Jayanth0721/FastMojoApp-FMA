# FastMojoApp (FMA) — Product, Engineering & Growth Roadmap

> **Current release line:** `v0.9.31` (`versionCode 32487`) — stay on `v0.9.x` until **Dioxus**, **FastAPI**, and the **latest LTS JDK** align cleanly for `v1.0.0`.

## North Star Pitch
**"Your offline files, media, and PDF studio — one app, zero cloud, zero ads."**

Lead with the 3 daily jobs FastMojoApp replaces:
1. **Files** — browse device storage, SD card, PC drives, and CasaOS fast.
2. **Gallery & Player** — view photos/GIFs and play local video/audio with full controls.
3. **Documents & Studio** — read PDF/DOCX/XLSX/PPTX/CSV, convert, sign, and OCR offline.

---

## Recommended Execution Order (Highest Impact First)

1. **`v0.9.27` — Performance & Smoothness** *(CTO)*
   - Virtualize / paginate 10k+ photo Gallery grids (avoid mounting all DOM nodes at once).
   - Replace base64 JSON image blobs for Office/PDF with cached binary HTTP routes (`/api/fs/office-media/...`).
2. **`v0.9.28` — Desktop File Manager & Unified Viewer Polish** *(PM)*
   - Simplify desktop File Manager: single clickable breadcrumb (no duplicate `Go` box) + contextual selection bar (hide disabled buttons until 1+ item selected).
   - Unify header, `⋮` menu, gestures, and dark/light tokens across Gallery, Video Player, Documents, and Reader.
3. **`v0.9.29` — Modularity & Diagnostics** *(CTO)*
   - Split monoliths safely: `frontend/src/pages/media.rs` (~9.4k lines), `files.rs` (~3.6k lines), `frontend/assets/app.css` (~18k lines).
   - Add local-only **Diagnostics Log** inside Settings (last 200 errors, MediaStore counts, thumbnail cache hit rate).
   - Add CI mobile + desktop layout smoke check (Home, Gallery tap, Video modal, Documents, overflow check).
4. **`v0.9.30` — Discovery, Docs & Community** *(CEO)*
   - Add `CONTRIBUTING.md`, issue templates, `good first issue` labels, and clean mobile/desktop screenshots/GIF in `README.md`.
   - Prepare listings for **Obtainium**, **F-Droid**, and **Winget**.
5. **`v1.0.0` Gate** *(All 3 Roles)*
   - Align with target **Dioxus + FastAPI + latest LTS JDK** versions.
   - Zero known layout overflows on mobile (360px–430px) & desktop (1280px–1920px).
   - In-place APK update verified across consecutive signed releases (`fastmojo-release.jks`).
   - Cold-start, Gallery scroll, and Document open meet smooth target feel.

---

## Goals by Role

### 1. Product Manager (User Pain → Daily Habit)
- [ ] Unify top bar, `⋮` menu, and gesture grammar across Photos, Videos, PDF, Office, and Files
- [ ] 10-second onboarding: ask *All Files Access* once, scan cleanly, land directly on populated tiles (no `0` flash)
- [x] Desktop File Manager simplification: single breadcrumb + contextual action bar when items are selected
- [x] Single global search (`Ctrl+K` / Home bar) spanning filenames + PDF/DOCX text + Vault notes *(unified Commands + Vault + Files search in `shell.rs`, `v0.9.31`)*
- [ ] Optional: higher-fidelity `.docx` preview (`docx-preview` or LibreOffice→PDF auto-detect on PC)

### 2. CTO (Reliability, Speed, Maintainability)
- [x] Paginate / virtualize Gallery grid for 10,000+ photos
- [x] Switch Office/PDF preview images from inline base64 JSON to cached binary HTTP endpoints *(Office in `v0.9.27`, PDF in `v0.9.30`)*
- [ ] Split `frontend/src/pages/media.rs` into focused submodules (`gallery`, `player`, `local_browser`)
- [ ] Split `frontend/assets/app.css` into scoped stylesheets (`base`, `home`, `files`, `media`, `reader`)
- [x] Add local-only Diagnostics Log view in Settings (last 200 errors, scan counts, cache stats) *(session ring-buffer shipped in `v0.9.29`)*
- [x] Add automated CI layout/overflow smoke check before release tagging *(added `.github/workflows/sanity-checks.yml` for version parity, CSS guard, format-string guard & `py_compile`)*
- [ ] Keep permanent Android release signing (`fastmojo-release.jks`) backed up safely outside git

### 3. CEO (Positioning, Trust, Growth)
- [x] Keep messaging focused on the 3 core offline workflows (Files, Media, PDF/Convert) *(refreshed `README.md` hero pitch + Obtainium install row)*
- [ ] Stay on `v0.9.x` stabilization/polish line until `v1.0.0` toolchain & quality gates are green
- [x] Publish `CONTRIBUTING.md` + `good first issue` labels to convert GitHub visitors into contributors *(updated `bug_report.yml` with Diagnostics Log + added `PULL_REQUEST_TEMPLATE.md` in `v0.9.30`)*
- [ ] Refresh `README.md` with crisp mobile + desktop screenshots/GIF
- [ ] Submit to **Obtainium**, **F-Droid**, and **Winget** after `v1.0.0`

### 4. Senior Engineer (Technical Depth, Reliability & Craft)
- [ ] Enforce strict Rust/Python API parity contracts (`/api/fs/*`, `/api/media/*`) with automated unit tests
- [ ] Add memory & cache budgets for PDFium, thumbnail disk cache, and WebView image decoding (LRU eviction)
- [ ] Replace ad-hoc inline `document::eval(...)` snippets with a tiny typed JS bridge helper module
- [ ] Break down remaining monoliths incrementally (`media.rs`, `files.rs`, `app.css`) with zero behavior change
- [ ] Profile cold-start time, MediaStore query latency, and 10k-item scroll FPS on a mid-range Android device
- [ ] Eliminate compiler warnings (`unused_mut`, `unused_imports`) across `android/core-rs` and `frontend`

### 5. Junior Engineer (Fresh Eyes & Innovative Ideas)
- [ ] **Smart Duplicate Finder**: detect duplicate photos/videos/PDFs locally (fast size + partial hash) to free phone storage
- [ ] **Quick Share Drop-Zone**: drag/drop or tap any file to generate an instant LAN QR download card
- [ ] **Floating Mini-Player**: keep audio playing smoothly across Home, Files, and Document Reader
- [ ] **Offline OCR-to-Search**: tap a button on any scanned PDF/image to extract text straight into Vault notes
- [ ] **Customizable Gesture Shortcuts**: let users pick swipe/double-tap actions in Gallery & Video Player
- [ ] **One-Tap "Clean Junk" Summary**: surface huge forgotten downloads, screen recordings, and APKs cleanly

---

## Already Shipped (Baseline @ `v0.9.26`)
- [x] Permanent self-signed Android release keystore (`fastmojo-release.jks`) wired in GitHub Secrets
- [x] Mobile File Manager 8-row toolbar collapsed behind `⋮` with larger 52px folder rows
- [x] Home **Storage → Manage >** modal listing Internal Storage, SD Card, PC drives & CasaOS
- [x] In-app Google-style reader for `.pdf`, `.docx`, `.xlsx`, `.pptx`, `.csv`, `.tsv`, `.md`, `.txt`
- [x] Continuous vertical PDF scroll + DOCX Print Layout toggle + embedded images & links (`Option A`)
- [x] Rich `⋮` menu (Find, Share, Go to page/slide, Copy text/path, Dark/Light reading mode, Print, Open with app, Download, Info)
- [x] Portrait-locked Android app (rotation unlocked only during ExoPlayer video playback)
- [x] Global `DocsCacheState` (instant reopen) + `HomeStatsCache`
- [x] Desktop Video Gallery 16:10 cards + `/api/media/local-thumb/{item_id}`
- [x] Sub-feature auto-hide sidebar with `←` Back returning straight to Home
