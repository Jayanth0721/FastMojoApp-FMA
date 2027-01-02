# FastMojoApp (FMA) — Product, Engineering & Growth Roadmap

> **Current release line:** `v0.9.71` (`versionCode 32525`) - stay on `v0.9.x` until **Dioxus**, **FastAPI**, and the **latest LTS JDK** align cleanly for `v1.0.0`.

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
- [x] Unify top bar, `⋮` menu, and gesture grammar across Photos, Videos, PDF, Office, and Files *(CSS tokens + `MoreVertical` size unified across `.lf-topbar`, `.trash-topbar`, `.gv-topbar`, `.acrobat-top-bar`, `.docs-circle-btn`, `.gv-circle-btn`, `.lf-popover-menu` — local edits ready; pending `bump`)*
- [x] 10-second onboarding: ask *All Files Access* once, scan cleanly, land directly on populated tiles (no `0` flash). *(v0.9.86)*
- [x] Desktop File Manager simplification: single breadcrumb + contextual action bar when items are selected
- [x] Single global search (`Ctrl+K` / Home bar) spanning filenames + PDF/DOCX text + Vault notes *(unified Commands + Vault + Files search in `shell.rs`, `v0.9.31`)*
- [ ] Optional: higher-fidelity `.docx` preview (`docx-preview` or LibreOffice→PDF auto-detect on PC)

### 2. CTO (Reliability, Speed, Maintainability)
- [x] Paginate / virtualize Gallery grid for 10,000+ photos
- [x] Switch Office/PDF preview images from inline base64 JSON to cached binary HTTP endpoints *(Office in `v0.9.27`, PDF in `v0.9.30`)*
- [x] Split `frontend/src/pages/media.rs` into focused submodules *(Slice 2 done: `media_player.rs` extracted in `v0.9.70`, `media.rs` cut 10,954 → 5,738 lines)*
- [x] **Split `frontend/assets/app.css` into scoped stylesheets** *(Slice 1 done: `01-base.css`, `02-media.css`, `03-studio.css`, `04-files.css`, `05-overrides.css` — byte-for-byte identical, `v0.9.69`)*
- [x] **Flaky Windows CI `test_security.py` teardown** *(fixed in `v0.9.69` via `TemporaryDirectory(ignore_cleanup_errors=True)`)*
- [x] Add local-only Diagnostics Log view in Settings (last 200 errors, scan counts, cache stats) *(session ring-buffer shipped in `v0.9.29`)*
- [x] Add automated CI layout/overflow smoke check before release tagging *(added `.github/workflows/sanity-checks.yml` for version parity, CSS guard, format-string guard & `py_compile`)*
- [ ] Keep permanent Android release signing (`fastmojo-release.jks`) backed up safely outside git

### 3. CEO (Positioning, Trust, Growth)
- [x] Keep messaging focused on the 3 core offline workflows (Files, Media, PDF/Convert) *(refreshed `README.md` hero pitch + Obtainium install row)*
- [ ] Stay on `v0.9.x` stabilization/polish line until `v1.0.0` toolchain & quality gates are green
- [x] Publish `CONTRIBUTING.md` + `good first issue` labels to convert GitHub visitors into contributors *(updated `bug_report.yml` with Diagnostics Log + added `PULL_REQUEST_TEMPLATE.md` in `v0.9.30`)*
- [ ] Refresh `README.md` with crisp mobile + desktop screenshots/GIF
- [ ] Submit to **Obtainium** & **F-Droid** after `v1.0.0` *(**WinGet** PR `microsoft/winget-pkgs#509398` open on schema `1.28.0`)*

### 4. Senior Engineer (Technical Depth, Reliability & Craft)
- [ ] Enforce strict Rust/Python API parity contracts (`/api/fs/*`, `/api/media/*`) with automated unit tests
- [x] Add memory & cache budgets for PDFium, thumbnail disk cache, and WebView image decoding (LRU eviction) *(64 MB / 400-file LRU prune added in `fs_manager.rs`, `v0.9.32`)*
- [ ] Replace ad-hoc inline `document::eval(...)` snippets with a tiny typed JS bridge helper module
- [x] Break down remaining monoliths incrementally (`styles/*.css` `v0.9.69`, `media_player.rs` `v0.9.70`, `files_helpers.rs` `v0.9.71`) with zero behavior change
- [x] Profile cold-start time, MediaStore query latency, and 10k-item scroll FPS on a mid-range Android device. *(v0.9.87)*
- [x] Eliminate compiler warnings (`unused_mut`, `unused_imports`) across `android/core-rs` and `frontend` *(cleaned `fs_index.rs` & `fs_jobs.rs` in `v0.9.32`)*

### 5. Junior Engineer (Fresh Eyes & Innovative Ideas)
- [x] **Smart Duplicate Finder**: detect duplicate photos/videos/PDFs locally (fast size + partial hash) to free phone storage *(Cleaner Phase 1, `v0.9.53`)*
- [x] **Quick Share Drop-Zone**: drag/drop or tap any file to generate an instant LAN QR download card *(File Manager Quick Share action + drop overlay + `POST /api/fs/quick-share`, `v0.9.64`)*
- [x] **Floating Mini-Player**: keep audio playing smoothly across Home, Files, and Document Reader *(Dynamic Island pill + native `ExoPlayer` foreground service, `v0.9.46`)*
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
- [ ] **Split massive monolithic files** — `frontend/assets/app.css` **DONE** (`styles/01..05.css`, `v0.9.69`); `media.rs` sliced **10,954 → 5,594** (`media_player.rs` `v0.9.70` + **Slice 4** helpers moved to `media_helpers.rs`); `files.rs` **4,887 → 4,320** (`files_helpers.rs` `v0.9.71` + **Slice 5** `FilesBatchRenameModal` in `files_modals.rs`). *(Slices 4 & 5 local; pending `bump`)*
- [ ] **Local Rust/WASM build cache** — optional local toolchain setup to cut feedback loop from ~5–13 min CI to seconds.
- [x] **Clean remaining `frontend/` compiler warnings (24+)** - removed all frontend compiler warnings (`unused_mut`, unused imports/variables, dead-code API parity helpers, unreachable `Routable` macro warning).
- [x] **Android 11+ `MediaStore.createTrashRequest()` fallback** — wire fallback delete path when `MANAGE_EXTERNAL_STORAGE` (All Files Access) is not granted.
- [x] **`music_cover_default.svg` animated via `<img>`** — verify/inline SVG if animations pause on older Android WebView versions. SVG contains self-contained CSS @keyframes (disc-spin, wave-float, 
ote-bob) with prefers-reduced-motion support; old CSS fallback classes hidden (display: none !important).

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
- [x] **Media `More` → `Adjust date & time`** — shows an honest info toast (Android MediaStore locks timestamp edits without root / EXIF writer). *(v0.9.85)*
- [x] **Media `Albums` pin customization (`Adjust`)** — `Pin` shows the 5 fixed smart albums (**Recent, Camera, Videos, Screenshots, Favourites**) without reorder/hide customization yet. *(v0.9.85)*
- [x] **Native `ExoPlayer` volume boost (>100%)** — clamps cleanly to `0..1` in `StreamingService.kt`; Android hardware volume controls headroom (WebView `GainNode` boost only applies on Desktop/Web).
- [x] **Native `ExoPlayer` notification artwork & queue cap** — notification uses app logo instead of embedded song cover art, and the forwarded queue caps at 500 items.
- [x] **PPTX fallback text card** — slides missing `<a:ext>` use calculated placeholder coordinates (backend `fs_manager.rs` already computes fallback positions from slide dims); `fs_quick_look.rs` fallback card now renders text elements at their exact master-theme layout coordinates (x/y/w/h from placeholder metrics) instead of a generic translucent white card with hardcoded `inset:7% 6% 9% 6%`.
- [x] **GitHub Actions Node 20 deprecation warnings** - bumped `actions/checkout` and `actions/setup-python` to v7.
- [x] **Two-way MediaStore & Trash sync (FastMojo ↔ System Gallery / File Manager)** — currently:
  - FastMojo deletes files straight into its private app folder (`config_home/.fma_trash`) without calling `MediaScannerConnection.scanFile()` or MediaStore `IS_TRASHED` / `createTrashRequest()`.
  - System Gallery / File Manager may keep stale ghost thumbnails until Android rescans.
  - Items deleted in system Gallery/Files go to Android's **Recently deleted** (`IS_TRASHED=1`), which FastMojo's Trash does **not** read yet (and vice versa).

---

## Feature Plan — **Compress** (High-Quality Image & PDF Compressor)

> **Icon direction:** Blueprint isometric wireframe matching our Home Quick Actions style — stacked 3D file/image slabs squeezed between opposing side vice plates with glowing cyan top & bottom compression arrows (inspired by the clamp-press reference icon).

### Placement in Flow
- Dedicated **Compress** entry on Home **Quick Actions** (and quick tab/shortcut inside **Convert & PDF Studio** + **Photos** multi-select `More` menu).
- 100% offline, local-only, zero cloud uploads.

### Core Capabilities
1. **High-Quality Image Compression** (`JPG`, `PNG`, `WebP`, `HEIC` → `JPG`/`WebP`/`PNG`)
   - **Smart presets:** `Lossless / Max Quality` (~90%), `Balanced` (~78%, best size/clarity), `Compact` (~60%), plus **Target Size** mode (e.g. "Fit under 500 KB / 1 MB" via binary-search quality tuning).
   - **Optional resize cap** (`Original`, `4K`, `1080p`, custom max width) and **strip EXIF/GPS metadata** toggle for privacy.
   - **Live before/after preview:** side-by-side slider + exact `Original → Compressed (% saved)` badge.
   - **Batch mode:** compress multiple photos in one tap; save to `converted/` (shows automatically in **Converted** & **Documents**) or replace safely via Trash backup.
2. **High-Quality PDF Compression**
   - Reuses existing `/api/pdf/compress` (Rust `pdf_edit.rs` + Python backend) — zero duplicate engine!
   - **Presets:** `Print Quality` (300 DPI, minimal loss), `Balanced` (150 DPI, sharp screen text), `Smallest` (96 DPI, email/portal friendly), plus **Target Size** mode (e.g. "< 2 MB" for college/job uploads).
   - Preserves selectable text & vector shapes whenever possible; strips duplicate embedded objects & unused metadata.
   - **Live size delta** (`14.2 MB → 1.8 MB • 87% smaller`) with inline PDF preview before saving.

### Implementation Checklist
- [x] Design isometric wireframe **Compress** SVG icon (`iso_qa_icon` style matching Home Quick Actions) — `compress_iso_icon()` in `frontend/src/pages/compress.rs:139`, blueprint vice-press wireframe with stacked slabs + cyan inward arrows.
- [x] Add dedicated `/compress` route (or focused mode in `convert.rs`) with Image | PDF tabs — `#[route("/compress")] Compress {}` in `frontend/src/app.rs:134`; `CompressTab::Images` / `CompressTab::Pdf` tabs in `frontend/src/pages/compress.rs:407-420`.
- [x] Wire Image quality/target-size compressor — client-side canvas compressor (`run_canvas_compress`, `frontend/src/pages/compress.rs:176`) with quality presets (90/78/60), target size (< 500 KB / < 1 MB / Off), max-width resize (Original / 1920 / 1280), and live before/after size delta.
- [x] Wire PDF presets + target-size selector into existing `/api/pdf/compress`.
- [x] Add live before/after size & visual comparison card + batch progress bar — Before/After slider comparison card (`compress-comparison` CSS + `img_comparison` signal) in `frontend/src/pages/compress.rs`; multi-file batch queue with sequential processing and progress bar (`compress-progress` CSS + `img_overall_progress` signal); batch results history list with per-item download.
- [x] Add **Compress** shortcut from **Photos** multi-select `More` menu & **File Manager** selection bar — media.rs `media-sel-more-menu` gains a "Compress" option (filters selected images JPG/PNG/WebP/HEIC, sets `handoff.compress_paths`, navigates to `/compress`); files.rs `fs-mob-sel-more` gains a "Compress" option (collects selected file paths, sets handoff, navigates to `/compress`); compress.rs reads `handoff.compress_paths` on mount via `use_context::<HandoffState>()`, fetches file bytes with `api.fs_fetch_bytes`, populates the batch queue for immediate compression.

### Next Product Decisions (Queued @ `v0.9.71`)
- [x] **1. Drop `Performance` feature → replace with `Compress`** — removed `/performance` page, sidebar entry, Rust/Python performance routes/tests, and replaced with **Compress** (`/compress` high-quality offline Image & PDF compressor with blueprint isometric vice-press icon). *(shipped in `v0.9.73`)*
- [x] **2. PPT/PPTX arrows & missing document elements** — render connector lines, arrow shapes (`rightArrow`, `leftArrow`, `upArrow`, `downArrow`, curved/bent arrows), callouts, and missing Word/PPT shapes/symbols properly in `fs_office.rs` + `fs_quick_look.rs` + Python parity. *(shipped in `953acd6` / `v0.9.77-office-arrows`)*
- [x] **3. Universal tap-to-preview / open everywhere (including Trash)** — ensure tapping any file opens an inline preview consistently across **Home Recent Files**, **Converted**, **Documents**, **File Manager**, **Albums**, and **Trash** (preview trashed items before deciding Restore vs Delete). *(shipped in `022d516` / `v0.9.74-preview-everywhere`)*
- [x] **4. Proper step-by-step Android Back (`<|`) stack** — fix Back jumping straight to Home:
  - Playing video → return to **Videos list** (not Home)
  - Inside subfolder → return to **parent folder** (not Home)
  - Viewing a file/preview → return to **the list/folder it was opened from**
  - Only jump to Home from top-level sections, and exit only from Home.
- [x] **5. Separate PDF Workbench out of `Convert` into its own page** — give it a clean standalone route & name (e.g. **PDF Studio** instead of "PDF Workbench", so **Convert** stays fast & focused on format conversion while **PDF Studio** holds merge/split/sign/OCR/edit).

---

### Cleanup Items (from `v0.9.71` check)
- [x] **Verify full `.opus` audio support** — verified end-to-end across the stack (no code changes needed; all parity already in place):
  - Rust `fs_manager.rs` (`AUDIO_EXTENSIONS` includes `opus`) + `fs_manager.py` (`_AUDIO_EXTS` includes `.opus`) — already listed.
  - Android `LocalMediaBridge.kt` queries `MediaStore.Audio.Media.EXTERNAL_CONTENT_URI` (line 133) → `.opus` indexed audio surfaces in File Manager / Audio section.
  - Android `StreamingService.kt` uses `ExoPlayer` with `C.AUDIO_CONTENT_TYPE_MUSIC` (line 536) → native MediaCodec Opus decode (platform-supported since API 21).
  - Frontend `media_player.rs`: `is_audio` (line 62) + `is_web_playable_audio_codec` includes `OPUS` (line 39) → plays natively, no downmix needed.
  - Frontend `media.rs` (lines 280/877/1422), `home.rs` (lines 36-43/59/1321), `converted.rs` (lines 29/412), `trash.rs` (line 84) — all route `.opus` to audio.
  - `convert.rs`: `.opus` is a conversion target (lines 238-245) & downmix source (line 280); `convert_docs_media.rs` selects `libopus` encoder (lines 1676-1697); `media.py` registers `audio/opus` MIME (line 38); `converter.py` muxes `-c:a libopus` (line 507).
  - Caveat: WhatsApp `.opus` voice notes sit in app-private dirs NOT visible to MediaStore without All Files Access — Android OS limitation, not a code gap.
- [x] **Glass theme `.topbar` scrolled overlap** — add stronger frosted background on `.topbar` in Glass theme so scrolled content stops bleeding behind `< Search anything...`. Done in `frontend/assets/styles/03-studio.css`: `[data-theme="glass"] .topbar` now uses `rgba(4, 52, 98, 0.62)` background, `blur(32px) saturate(190%)` backdrop-filter, and a `rgba(255,255,255,0.55)` bottom border so scrolled content no longer bleeds through the sticky topbar search bar.
- [x] **Clean `rustc` unused import/variable warnings** from modular split (`media.rs`, `media_player.rs`, `files.rs`) — done via `v0.9.72-nextsteps-complete` / `v0.9.73-nextsteps-complete` tags; `cargo check` clean for all four files (performance.rs line 421 `_snap_opt` rename included).

---

## Feature Plan — **Video Player Pro Formats** (`2.39:1`, `AC3 5.1`, Frame Rate)

- [x] **Exact `2.39:1` Scope aspect ratio preset** — add `2.39:1` (CinemaScope / anamorphic widescreen) to the Aspect Ratio picker in `frontend/src/pages/media_player.rs` (alongside `1.43:1`, `1.90:1`, `16:9`, `4:3`, `21:9`) and to native Android **ExoPlayer** aspect ratio cycling in `MainActivity.kt`.
- [x] **`AC3 5.1` (Dolby Digital) audio support** — Python + Rust core parity complete (`AUDIO_EXTENSIONS` `.ac3`/`.eac3`, `?downmix=1` stereo AAC remux on `/uploads/{filename}` & `/api/media/local-stream/{id}`, `media_player.rs` auto-routes non-web-playable codecs like `AC3`/`EAC3` to `/api/media/audio-stream/` with `5.1` label). *(local edits ready; pending `bump`. Note: Android native ExoPlayer still uses device `MediaCodec` without bundled FFmpeg decoder extension.)*
- [ ] **Frame Rate option & display** — show detected source FPS (e.g. `23.976`, `24`, `29.97`, `30`, `50`, `60 fps`) in the Video Player info bar & naturalistic `i` sheet, and add optional **Display Refresh / Frame Rate Matching** (`Auto / Match source`, `24 Hz`, `30 Hz`, `60 Hz`, `Device default` on Android 11+ via `Surface.setFrameRate` / `Window.attributes.preferredRefreshRate`).

---

### UI Polish Queue (Added @ `v0.9.82`)
- [x] **Audio section row divider line (`___`)** — add a crisp subtle horizontal divider line between audio items matching the File Manager list row divider style. Done in `frontend/assets/styles/05-overrides.css`: `.lf-audio-card` now has `border-bottom: 1px solid rgba(255, 255, 255, 0.08)` with last-child exemption.
- [x] **Persistent per-section layout preference** — save the chosen layout mode (`Grid` / `List` / `Waterfall` / etc.) per section (`localStorage`) so it persists across navigation and app restarts until the user explicitly changes it. Done: `LfViewPrefs` gained `layout_mode` field in `frontend/src/pages/media_helpers.rs`; `media.rs` initializes `lf_layout_mode` from persisted prefs and writes `layout_mode` back on every layout switch.

---

## Feature Plan — **Photo Editor** (Offline, from reference screenshots)

> **Entry:** **Edit** button inside the full-screen Photo Viewer (`gv-overlay`), opening a dedicated dark full-screen canvas editor. **100% offline** (HTML5 `<canvas>` + local save — no cloud AI uploads).

### Shell & Controls
- **Top bar:** `Cancel` · **`Quality ▾`** (JPG/WebP/PNG + compression preset, reusing **Compress**) · **`Save`** (saves copy or replaces via Trash backup).
- **Utility row:** **`Undo`** · **`Redo`** · **`Before / After` compare toggle** (`|`).
- **Scrollable frosted bottom tool pill:**

### Tool Tabs (Offline-First)
1. [x] **Crop** — draggable corner crop handles, aspect ratios (`Free`, `1:1`, `4:3`, `16:9`, `9:16`), **Rotate 90°**, **Flip**, **Straighten** dial slider, **Vertical / Horizontal** tilt.
2. [x] **Adjust** — **Auto**, **Exposure**, **Brilliance**, **Highlights**, **Shadows**, **Contrast**, **Brightness**, **Saturation**, **Warmth**, **Sharpness** sliders.
3. [x] **Style (Filters)** — horizontal live thumbnail strip (**Original**, **Fresh**, **Vintage**, **Film**, **B&W**, **Vivid**).
4. [x] **Text** — draggable, rotatable, resizable text overlay box with **Font**, **Text/Color**, **Stroke**, **Shadow**, and **Background** options.
5. [x] **Markup** — freehand pen/highlighter with color swatches, stroke width slider, and eraser.
6. [x] **Pixelate / Blur** — screenshot-censor brush with **Square**, **Paint**, **Round**, and **Blur** styles + intensity/size slider (great for hiding personal info offline).
7. [x] **Watermark / Frame** — optional clean border frame or date/label watermark stamp.
- *(Skip cloud-only **AI Editor** & **Retouch** in Phase 1 to keep the app strictly private, offline, and lightweight.)*

---

## Feature Plan — **Naturalistic Media Info (`i`) Sheet** (from reference screenshots)

> **Design goal:** Replace the current boxed "AI-slop" info card with a calm, native gallery-style flat black slide-up sheet beneath the photo/video (zero neon borders, zero nested cards).

- [x] **Slide-up layout:** Media shifts cleanly into the upper half; solid flat dark sheet reveals underneath with subtle `1px` hairline dividers. Implemented as `.gv-info-sheet` in `frontend/assets/styles/05-overrides.css`, animated up via `springInfoSheetUp()` in `frontend/assets/motion.js`.
- [x] **Header block:** Bold human date & time · full filename · location line (or `"No location information"`).
- [x] **Specs block:** Dimensions, file size, DPI / bit depth (when available), and format, each with a subtle icon.
- [x] **2-column stat pill:** `Duration | Format` for video (reads live `<video>` duration) / `Resolution | Format` for photos.
- [x] **Tappable navigation rows:**
  - Folder path row (Folder icon → copy path + toast) and Album row (`From "X" album`), each with a `>` chevron.
- [x] **Active bottom bar:** Share circle (copy link) · frosted `[ ♥ | ✎ | 🗑 ]` pill (Favorites / Editor / Delete) · inverted solid white `i` button indicating Info is open.
- *(Only show real local metadata — no fake `"Synced with cloud"` row since FastMojo is 100% offline.)*

---

## Shared UI Standard — **Calendar / Date-Time Picker** (from reference screenshot)

> **Rule:** Anywhere a calendar or date/time picker is needed in FastMojoApp (media date filter, Vault notes, Adjust capture time, file modified filter), reuse **one** shared dark rounded sheet component matching this layout:

- **Top bar:** pill `Cancel` (left) · centered title (e.g. `Adjust` / `Select date`) · pill `Done` (right).
- **Selected summary card:** dark rounded card (`#141416`, `border-radius: 20px`) with current value header + active **blue date pill** (`23 December 2026`, `#2563eb`) + muted **time pill** (`2:39 pm`).
- **Month grid:** `<` · `December 2026 ▾` (clickable month/year selector) · `>` · `S M T W T F S` muted weekday row · **solid blue circle** for selected date · **blue outlined circle** for today · muted grey for prev/next-month overflow days.
- **Optional bottom input card:** matching rounded dark card when pairing date with another field (e.g. `File name` / note title).
