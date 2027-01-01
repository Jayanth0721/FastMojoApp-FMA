# FastMojoApp (FMA) — Product, Engineering & Growth Roadmap

> **Current release line:** `v0.9.68` (`versionCode 32522`) - stay on `v0.9.x` until **Dioxus**, **FastAPI**, and the **latest LTS JDK** align cleanly for `v1.0.0`.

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
- [x] Add memory & cache budgets for PDFium, thumbnail disk cache, and WebView image decoding (LRU eviction) *(64 MB / 400-file LRU prune added in `fs_manager.rs`, `v0.9.32`)*
- [ ] Replace ad-hoc inline `document::eval(...)` snippets with a tiny typed JS bridge helper module
- [ ] Break down remaining monoliths incrementally (`media.rs`, `files.rs`, `app.css`) with zero behavior change
- [ ] Profile cold-start time, MediaStore query latency, and 10k-item scroll FPS on a mid-range Android device
- [x] Eliminate compiler warnings (`unused_mut`, `unused_imports`) across `android/core-rs` and `frontend` *(cleaned `fs_index.rs` & `fs_jobs.rs` in `v0.9.32`)*

### 5. Junior Engineer (Fresh Eyes & Innovative Ideas)
- [x] **Smart Duplicate Finder**: detect duplicate photos/videos/PDFs locally (fast size + partial hash) to free phone storage *(Cleaner Phase 1, `v0.9.53`)*
- [x] **Quick Share Drop-Zone**: drag/drop or tap any file to generate an instant LAN QR download card *(File Manager Quick Share action + drop overlay + `POST /api/fs/quick-share`, `v0.9.64`)*
- [ ] **Floating Mini-Player**: keep audio playing smoothly across Home, Files, and Document Reader
- [x] **Offline OCR-to-Search**: tap a button on any scanned PDF/image to extract text straight into Vault notes *(Quick Look top-bar + menu "Extract text to Vault (OCR)" with `OCR_<name>.md` notes and collision-safe naming, `v0.9.66`)*
- [x] **Customizable Gesture Shortcuts**: let users pick swipe/double-tap actions in Gallery & Video Player *(Settings > Gesture Shortcuts with local-only `fma_gesture_prefs` persistence for Gallery swipe/double-tap and Video Player horizontal/vertical swipes + double-tap, `v0.9.67`)*
- [x] **One-Tap "Clean Junk" Summary**: surface huge forgotten downloads, screen recordings, and APKs cleanly *(Cleaner Phase 1 junk summary, `v0.9.53`)*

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

---

## Pending / Deferred Flaws (from `v0.9.45` Audit)

### High Impact (Fixed Locally — ready for `v0.9.46` bump)
- [x] **Background audio dies on swipe from Recents** — moved Android audio to native `ExoPlayer` inside `StreamingService.kt` with `content://` MediaStore resolution, queue-based Prev/Next/auto-advance, `onTaskRemoved` survival, and `CoreBridge.stopLocalServer()` guard.
- [x] **Windows Python PPTX `<p:bg><a:blipFill>` background parity** — added `bg_image` extraction in `backend/routers/fs_manager.py` (master/layout + slide loops) and fixed `bgel` → `el` typo.
- [x] **Inline PDF preview in Converted & Home Recent Files** — added inline `<iframe>` preview for PDFs in `converted.rs` and `home.rs`.
- [x] **Per-item permanent delete in Trash** — added `POST /api/fs/trash/delete` (Rust + Python) with strict trash-dir containment check and `Delete (N)` UI in `trash.rs`.

### Medium Impact
- [x] **Document thumbnails (PDF page-1)** — `files.rs` Documents view renders lazy `/api/fs/pdf-page?path=...&page=1&scale=0.45` thumbnails (Rust PDFium + Python PyMuPDF) with capture-phase `error` fallback to the red `PDF` badge.
- [ ] **Split massive monolithic files** — `frontend/src/pages/media.rs` (~9.8k lines), `frontend/src/pages/files.rs` (~4.5k lines), `frontend/assets/app.css` (~19.7k lines). Do incrementally once on a green CI baseline.
- [ ] **Local Rust/WASM build cache** — optional local toolchain setup to cut feedback loop from ~5–13 min CI to seconds.
- [x] **Clean remaining `frontend/` compiler warnings (24+)** - removed all frontend compiler warnings (`unused_mut`, unused imports/variables, dead-code API parity helpers, unreachable `Routable` macro warning).
- [x] **Android 11+ `MediaStore.createTrashRequest()` fallback** — wire fallback delete path when `MANAGE_EXTERNAL_STORAGE` (All Files Access) is not granted.
- [ ] **`music_cover_default.svg` animated via `<img>`** — verify/inline SVG if animations pause on older Android WebView versions.

### Low Impact
- [x] **Deduplicate double-layer `app.css` overrides** - consolidated older rules superseded by bottom `@media` / `!important` overrides and removed exact duplicate rule blocks (466 lines) while preserving cascade/fallbacks, with a CI duplicate-rule guard (`v0.9.68`).
- [x] **PPTX/DOCX edge-case layout fidelity** - nested tables (DOCX + PPTX), PPTX SmartArt/chart extraction, OMML equation linearization, and slide text wrap/line-spacing metrics with Python/Rust extraction parity and Quick Look cards (`v0.9.68`).
- [x] **DOCX/PPTX/TXT page-1 thumbnails** — backend generates page-1 thumbnails for `.docx`/`.pptx` (via LibreOffice/Word → PDF → PyMuPDF page-1 render) and `.txt`/`.md`/`.rtf` (Pillow text render); served via `GET /api/fs/thumbnail?path=...` with disk cache; frontend `files.rs` renders thumbnails instead of format badges for these types.
- [x] **Inline `document::eval(...)` cleanup** — added `frontend/src/components/js_bridge.rs` with typed helpers (`player_toggle`, `player_seek`, `set_player_volume`, `player_mute_toggle`, `player_screenshot`, `print_page`, `sleep`, `click_element`, `open_new_tab`, `set_orientation`, etc.); migrated ~15 repeated `document::eval` patterns in `media.rs` key-handler and UI buttons to the helpers.

---

## Upcoming Modules Analysis — Cleaner & Performance

### 1. Cleaner (TreeSize + Revo Uninstaller–inspired)
- **Placement in flow:** Main sidebar under **Vault** (alongside Files / Media / Convert / Vault); links directly into existing `fs_index` + `Trash`.
- **Android (no root constraints):**
  - **Realistic & high value:** TreeSize-style folder size breakdown (reusing `fs_manager` directory walk + `fs_index`), big-file finder (APKs, screen recordings, WhatsApp media), empty/orphan folder scanner, and duplicate detector (size + partial Blake3/SHA-256 hash).
  - **OS limit:** Android forbids deleting other apps' private `/data/data/*` caches or silently uninstalling apps (uninstall requires system `ACTION_DELETE` intent).
- **Windows:**
  - Full TreeSize-style NTFS/folder treemap + top-100 largest files.
  - Revo-style leftover scan: read `Uninstall` registry keys, run official uninstaller, then show **optional, review-before-delete** leftover files/folders (`%APPDATA%`, `%LOCALAPPDATA%`, `ProgramData`) and orphan registry entries (never auto-delete registry!).
- **Recommended rollout:**
  1. Phase 1: Cross-platform **Space Analyzer** (folder sizes + largest files + duplicate finder) — zero extra permissions beyond existing Files access.
  2. Phase 2: **Windows Safe Leftover Cleaner** (read-only preview → move to Trash first) - shipped in v0.9.55 (Cleaner Leftovers tab).

### 2. Performance (Cross-platform Rust Task Manager)
- **Reference repos analyzed:**
  - **Windows — [RustWTM/RustWTM](https://github.com/RustWTM/RustWTM):** modular Rust workspace (`wtm-sys` Win32/NT APIs, `wtm-core` process tree/sampling, `wtm-policy` governor rules, `wtm-ipc`, `wtm-service`, `wtm-gui`). Best ideas to borrow into FastMojoApp: **process list/tree**, **CPU/RAM/disk/net timelines**, **file-lock & port inspector** ("what is locking this file/port?"), and **time-travel spike view**. Avoid bundling its SYSTEM governor service initially (keep FastMojo lightweight & zero UAC prompts).
  - **Android — [HusniHeartnet/android-rust-taskmanager](https://github.com/HusniHeartnet/android-rust-taskmanager):** Rust-native monitor with **two tiers**:
    - *Basic Mode (no extra setup):* device RAM, storage, battery/temp via standard Android APIs, FastMojo's own CPU/cache metrics, network stats.
    - *Detailed Mode (optional):* lightweight helper launched via **Shizuku** or Android **Wireless Debugging** to read per-app CPU/RAM, thermal zones, and boot/startup apps that Android normally hides.
- **Placement in flow:** Main sidebar right under **Cleaner**; reuses FastMojo's existing local Diagnostics & Settings server health.
- **Recommended rollout:**
  1. Phase 1 (**Basic cross-platform**): shipped in v0.9.56 - live read-only performance snapshot (Windows Win32 FFI + Android/Linux `/proc`/`sysfs`) and Dioxus CPU/RAM/disk/network/battery/thermal cards with sparklines.
  2. Phase 2 (**Windows deep tools**): shipped in v0.9.60 - Port/file-lock inspector + startup app viewer (inspired by `RustWTM`).
  3. Phase 3 (**Android Detailed Mode**): shipped in v0.9.61 - Android `/proc/net/tcp`/`/proc/net/udp` port inspector, `/proc/*/fd/` file-lock scanner, and honest PackageManager startup-apps notice; frontend `Overview | Ports | File Locks | Startup` tabs render on all platforms with backend `supported` flag gating data.

---

## Flaws / Gaps Found in `v0.9.46–v0.9.48` Changes
- [x] **File Manager folder child item count (`N items`)** - `FsEntry` API now includes child count (Rust + Python parity), and mobile rows show `N items | Size | DD/MM/YYYY`.
- [x] **File Manager `+` → `Add files` selector** - dedicated hidden upload input inside `files.rs` works reliably on every subview.
- [x] **Favourites live in `localStorage` only** — doesn't sync with Android MediaStore `IS_FAVORITE`, so FastMojo and system Gallery favourites are separate.
- [ ] **Media `More` → `Adjust date & time`** — shows an honest info toast (Android MediaStore locks timestamp edits without root / EXIF writer).
- [ ] **Media `Albums` pin customization (`Adjust`)** — `Pin` shows the 5 fixed smart albums (**Recent, Camera, Videos, Screenshots, Favourites**) without reorder/hide customization yet.
- [ ] **Native `ExoPlayer` volume boost (>100%)** — clamps cleanly to `0..1` in `StreamingService.kt`; Android hardware volume controls headroom (WebView `GainNode` boost only applies on Desktop/Web).
- [x] **Native `ExoPlayer` notification artwork & queue cap** — notification uses app logo instead of embedded song cover art, and the forwarded queue caps at 500 items.
- [ ] **PPTX fallback text card** — slides missing `<a:ext>` use calculated placeholder coordinates (and `fs_quick_look.rs` fallback card uses a generic translucent white card) rather than exact master theme layout metrics.
- [x] **GitHub Actions Node 20 deprecation warnings** - bumped `actions/checkout` and `actions/setup-python` to v7.
- [x] **Two-way MediaStore & Trash sync (FastMojo ↔ System Gallery / File Manager)** — currently:
  - FastMojo deletes files straight into its private app folder (`config_home/.fma_trash`) without calling `MediaScannerConnection.scanFile()` or MediaStore `IS_TRASHED` / `createTrashRequest()`.
  - System Gallery / File Manager may keep stale ghost thumbnails until Android rescans.
  - Items deleted in system Gallery/Files go to Android's **Recently deleted** (`IS_TRASHED=1`), which FastMojo's Trash does **not** read yet (and vice versa).
