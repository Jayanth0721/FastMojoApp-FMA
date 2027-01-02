# Changelog

All notable changes to **FastMojoApp (FMA)** are documented in this file.

## [v0.9.105]
### Changed
- **File Manager Quick Action icon (`home.rs`)** — Replaced the overlapping diamond-box folder icon with a crisp open folder featuring a raised left tab, staggered peeking document sheets, cyan top lip, and minimal center latch matching the blueprint `#0c121d` / `#f8fafc` / `#38bdf8` icon family.

## [v0.9.104]
### Fixed
- **Video player seeking stall & stutter (`player_engine.js`, `media.rs`)** — Scrubber now only previews the bar during `pointermove` and commits `v.currentTime` once on `pointerup`/`pointercancel` (stops flooding HTTP `206` seeks & resetting the WebView decoder), resumes `audioCtx` and playback on `seeked`, and bumps `STREAM_CHUNK_BYTES` from `64 KiB → 256 KiB` for 4× fewer stream yields per seek.
- **Audio / Videos / Local Folder row divider (`___`) (`05-overrides.css`)** — Added `border-bottom: 1px solid rgba(255, 255, 255, 0.10)` + `border-radius: 0` on `.lf-folder-row` list rows (`:last-child` & grid cards exempted).
- **Light (`[data-theme="light"]`) theme support (`05-overrides.css`)** — Added crisp light-mode surfaces, text colors, and hairline dividers for Audio, Videos, Local Folders (`.lf-shell`, `.lf-topbar`, `.lf-folder-row`, `.lf-audio-card*`, `.lf-popover-menu`), and File Manager (`.fs-shell`, `.fs-pane`, `.fs-toolbar`, `.fs-sidebar`, `.fs-row`, `.fs-list-row`, `.fs-tile`, `.fs-card`).

## [v0.9.103]
### Fixed
- **Floating document page slider (`.fma-doc-scrubber` in `app.rs`, `05-overrides.css`)** — Fixed selector mismatch (`.acrobat-canvas` → `.acrobat-page-scroll`, added `.fs-quicklook-pdf-page` / `.fs-office-slide` page counting) and raised `z-index: 1090 → 3200` so the `1/21` + `↕` scrubber sits above Quick Look (`2600`).

### Changed
- **Renamed `"PDF Studio"` → `"File Studio"`** across sidebar, command palette, Home quick-convert link, and page header (`shell.rs`, `home.rs`, `pdf_studio.rs`). Route `/pdf-studio` preserved.
- **Simplified File Studio reader header (`pdf_workbench.rs`)** — Hidden red `Open PDF` button when a document is open (keeps `<` Back + filename) and hidden `Tool: Select / Pan` + instruction subbar during normal reading mode.
- **Recent documents list (`pdf_studio.rs`, `pdf_workbench.rs`)** — Persists last 15 opened documents (`PDF`, `PPTX`, `DOCX`, etc.) in `localStorage["fma_recent_docs"]` with format badges and `Clear` button.

## [v0.9.102]
### Fixed
- **WASM build (`cleaner.rs`)** — Replaced `let sc_is_android = ...;` inside Dioxus `rsx!` `if let` block (`error: expected identifier` on `v0.9.101`) with `is_android_scan_path(&sc.path)` helper.

### Changed
- **PDF Studio (`pdf_studio.rs`, `pdf_workbench.rs`)** — Added `Saved PDFs` header shortcut (`Route::Converted {}`) and removed unused `mut` warnings on `toast` and `continuous_pages`.
- **Docs (`troubleshoot_assist.md`)** — Added Patterns #18 (`web_sys::Window::navigator()` `E0599`) and #19 (`let` inside `rsx!`).

## [v0.9.101]
### Fixed
- **WASM build (`cleaner.rs`)** — Replaced `web_sys::Window::navigator()` (missing `Navigator` feature, `E0599` on `v0.9.99`/`v0.9.100`) with `sc.path.starts_with("/storage/")`, matching `home.rs`.

### Changed
- **Route parity check (`scripts/check_route_parity.py`)** — Automated FastAPI vs Axum `core-rs` route diff wired into `sanity-checks.yml` (**164/169 = 97.0%** matched).
- **Static JS extraction (`music_engine.js`)** — Moved 118-line inline `window.__fma_music` / MediaSession bridge out of `music_player.rs` (`812 → 692`) into `frontend/assets/music_engine.js` (auto-checked by CI `node --check`).
- **Exception hardening (`config.py`, `converter.py`)** — Narrowed silent `except Exception: pass` to targeted exception types + warning/failure logging (`bare except:` = `0`).
- **CSS split (`02-media.css`)** — Split `8,046` lines cleanly into `02-media.css` (`3,924`) + `02b-media-viewer.css` (`4,122`) preserving exact cascade order.
- **Playwright smoke test (`scripts/smoke_test.py`)** — Added standalone core-route UI smoke checker across 9 routes.

## [v0.9.100]
### Fixed
- **Android `core-rs` build (`pdf_edit_redact.rs`)** — Added missing `BTreeMap` import (`use std::collections::{BTreeMap, HashSet};`), fixing `E0425` at line `211`.

### Changed
- **Production `.unwrap()` cleanup (`4 → 0`)** — Eliminated all remaining non-test `.unwrap()` calls across `android/core-rs/src/` (`fs_jobs.rs`, `convert_data.rs`, `convert_extract.rs`).
- **Static JS extraction & CI syntax guard** — Moved 647-line inline Web Audio/gesture/fullscreen JS out of `media_player.rs` into `frontend/assets/player_engine.js` (`-651` lines) and added `node --check frontend/assets/*.js` in `sanity-checks.yml`.
- **Monolith split Slice 21 (`not_found.rs`)** — Moved WASM physics simulation out of `not_found.rs` (`2,735 → 293` lines, `-89%`) into `not_found_sim.rs`.
- **Release tooling & CI efficiency** — Added `scripts/bump_version.py` (single-command 9-file + `versionCode` bumper) and `concurrency: cancel-in-progress: true` on `build-android.yml` & `sanity-checks.yml`.
- **Docs (`troubleshoot_assist.md`)** — Expanded Pattern #17 (`v0.9.97`–`v0.9.99` extraction pitfalls) and documented `0.9.100+` patch numbering.

## [v0.9.99]
### Fixed
- **Android `core-rs` build (`convert_data.rs`)** — Restored `use std::sync::atomic::Ordering;` (fixes `E0433` on `BATCH_ZIP_SEQ.fetch_add`).
- **2–3 hr movie black/disclaimer thumbnails (`LocalMediaBridge.kt`)** — Duration-aware `MediaMetadataRetriever` fallback (`10%` capped `10m` → `2%` capped `2m` → `30s` → `10s` → `3s` → `1s` → `0s`) with `< 18` darkness threshold and immediate bitmap recycling.
- **CleanUP storage card (`cleaner.rs`)** — Renamed misleading `Total size` to `Scanned size`, replaced raw `"0"` leaf label for `/storage/emulated/0` with `Internal Storage · accessible files`, and switched Android `fmt_bytes` to SI `1000`-based GB matching OEM Settings/Files.

### Changed
- **Monolith split Slices 18–20 (refactor, zero behavior change)** — Extracted **1,959 lines** into focused modules:
  - `media.rs` → `media_subtitles.rs` (`-771`: sidecar discovery, decoding, SRT/ASS/SMI/LRC → WebVTT)
  - `convert_docs_media.rs` → `convert_extract.rs` (`-532`: pure PDF/DOCX/PPTX/HTML/EPUB/RTF text extractors)
  - `pdf_edit.rs` → `pdf_edit_redact.rs` (`-656`: content-stream redaction engine & zlib/stream helpers)
- **Docs (`troubleshoot_assist.md`)** — Added Pattern #17 (monolith extraction pitfalls).

## [v0.9.98]
### Fixed
- **Android `core-rs` build (`vault_types.rs`, `vault.rs`)** — Moved dangling `///` doc comment from EOF of `vault_types.rs` back above `extract_form_fields` in `vault.rs`, added `use std::sync::Mutex;`, and marked `SNAPSHOT_LOCK` and `TemplateDef.body` `pub(crate)`.

### Changed
- **Monolith split Slices 16–17 (refactor, zero behavior change)** — Extracted **459 lines** into focused modules:
  - `convert_data.rs` → `convert_data_types.rs` (extension lists, archive limits, `TempDirGuard`, `BoundedWriter`, `validate_archive_entry_path`)
  - `fs_pane.rs` → `fs_pane_state.rs` (`Pane`, `Tab`, `ExplorerState`, `ModalKind`, `BatchState`, `ResizeState`, `UiState`)

## [v0.9.97]
### Changed
- **Monolith split Slices 12–15 (refactor, zero behavior change)** — Extracted **646 lines** of constants, types, validators, and pure helpers into focused modules:
  - `fs_manager.rs` → `fs_manager_types.rs` (limits, extension lists, validators, `FsEntry`, `entry_kind`, `mime_for`)
  - `vault.rs` → `vault_types.rs` (limits, structs, built-in templates, path validators, UTC date helpers)
  - `fs_jobs.rs` → `fs_jobs_util.rs` (constants, monotonic ID, UTC stamp/ISO date, JSON helpers)
  - `pdf_studio.py` → `pdf_studio_helpers.py` (limits, PDF/OCR/image helpers; `test_pdf_studio.py` 9/9 green)

## [v0.9.96]
### Changed
- **Monolith split Slices 6–11 (refactor, zero behavior change)** — Extracted **1,521 lines** of pure models, constants, and low-level helpers into focused modules:
  - `pdf_workbench.rs` → `pdf_workbench_model.rs` (types, `ALL_PALETTE_TOOLS`, geometry/history helpers)
  - `media_player.rs` → `media_player_helpers.rs` (`extract_local_stream_id`, `is_web_playable_audio_codec`, `FPS_SETUP_JS`, `EqBandSlider`)
  - `fs_pane.rs` → `fs_pane_prefs.rs` (layout constants, view/sort/compare enums, per-folder preferences)
  - `pdf_edit.rs` → `pdf_edit_geom.rs` (low-level `lopdf` I/O, page-spec, box inheritance, object helpers)
  - `fs_office.rs` → `fs_office_types.rs` (preview structs, limits, OOXML/ZIP helpers)
  - `convert_docs_media.rs` → `convert_formats.rs` (format tables, limits, `TempFileGuard`, filename helpers)

## [v0.9.95]
### Added
- **Photo Editor Phase 2 polish (`photo_editor.rs`, `05-overrides.css`)** — Added live `52×52px` thumbnail filter previews inside the **Style** tab (`Original`, `Fresh`, `Vintage`, `Film`, `B&W`, `Vivid`), **Text** font selector (`System`, `Serif`, `Mono`, `Impact`) plus `Size` (`18..=96px`) and `X`/`Y` position (`10..=90%`) sliders on canvas, and **Tilt H / Tilt V** skew sliders (`-25°..=25°`) inside the **Crop** tab.

## [v0.9.94]
### Fixed
- **Video swipe left/right root cause (`media.rs`, `media_player.rs`)** — Local Android videos previously received the empty server `ordered_names` list, so `#theatre-prev-btn` / `#theatre-next-btn` were never rendered in the DOM. Now builds `player_playlist` from local folder/timeline items matching the same category and syncs `queue` reactively when switching items.
- **Black / broken video thumbnails (`LocalMediaBridge.kt`)** — Detects `null` or nearly-black frame-0 video thumbnails and falls back to `MediaMetadataRetriever.getFrameAtTime(3s → 1s → 0s)`.
- **Duration `-00:00` while playing (`media_player.rs`)** — Bound `ondurationchange = updateMeta` and shows `--:--` instead of `-00:00` when WebView reports `NaN` / `Infinity` duration.

### Changed
- **Removed `Future Work` page** — Deleted `roadmap.rs` and removed the `Future Work` sidebar entry and `/roadmap` route; moved the single pinned `PDF section improvements required` sticky note into **About** (`about.rs`).

## [v0.9.93]
### Added
- **Sidebar isometric icons (`Compress` & `PDF Studio`)** — Replaced generic icons with the blueprint isometric vice-press icon (`Compress`) and a custom stacked-document + blue-strap + 3-folder isometric icon (`PDF Studio` / Workbench).
- **Universal document fast-scroll thumb (`1/21` + `↕`)** — Added a floating draggable right-edge page indicator & scrubber across PDF Studio, Quick Look, and Office/document viewers (`app.rs`, `05-overrides.css`).

## [v0.9.92]
### Fixed
- **Genuine decoded video FPS counter (`media_player.rs`)** — Upgraded live FPS measurement from screen refresh `requestAnimationFrame` to real decoded video frames (`requestVideoFrameCallback`, fallback `getVideoPlaybackQuality().totalVideoFrames`) with 1-decimal readout (`24.0 FPS`, `23.9 FPS`, `59.9 FPS`).
- **Windows Explorer storage math & interactive drive switcher (`home.rs`)** — Switched desktop drives (and Drives modal) to binary `1024`-based GB matching Windows Explorer (`308 GB`, `173 GB free`) while keeping `1000`-based SI for Android OEM storage. Added clickable drive pills (`C:`, `D:`, `E:`) right inside the Home Storage card.
- **PDF Studio crisp continuous scroll & full-screen default (`pdf_workbench.rs`)** — Added `continuous_pages` HiDPI pre-render cache (`z.max(1.35)`, up to 12 pages) so non-active pages are sharp instead of upscaled thumbnails; default-hid the right `Pages` side panel for wider reading.

## [v0.9.91]
### Fixed
- **Critical startup fix on Android & Windows (`app.rs`)** — Removed a single-line JS `//` comment inside a Rust `\`-continued string literal in `__fma_get_back_target` that commented out the rest of the injected function and caused a `SyntaxError: Unexpected end of input` on launch (which left Storage & Home counts stuck at `0` / `Unavailable`).

### Docs
- Updated `troubleshoot_assist.md` with pattern #14.

## [v0.9.90]
### Added
- **Blueprint isometric `CleanUP` icon (`cleaner.rs`, `shell.rs`)** — Replaced generic sliders icon with a custom HDD + cyan platter + broom + sparkle isometric SVG in both the `CleanUP` hero header and sidebar navigation.
- **Display Refresh / Frame Rate option (`media_player.rs`, `MainActivity.kt`)** — Added `FPS` / `24Hz` / `30Hz` / `60Hz` refresh-rate matcher chip wired to Android `Window.attributes.preferredRefreshRate` (resets to `Auto` on close).
- **Shared Calendar / Date-Time Picker (`components/date_picker.rs`)** — Added reusable dark rounded `DateTimePicker` sheet matching our UI standard (`Cancel` / title / blue `Done` pill, `#141416` rounded card, `#2563eb` selected date pill & circle, today outline, month jump grid, optional time & note input card).

## [v0.9.88]
### Added
- **Offline Photo Editor (`photo_editor.rs`)** — Full-screen dark HTML5 `<canvas>` editor opened from the Photo Viewer **`Edit` (`✎`)** button (100% offline, zero cloud uploads). Includes `Cancel` / `Quality ▾` (`JPG 92%`, `JPG 80%`, `WebP 85%`, `PNG Lossless`) / `Save`, `Undo` / `Redo` / `Before / After` compare toggle, and all 7 tool tabs: **Crop**, **Adjust**, **Style**, **Text**, **Markup**, **Pixelate / Blur**, and **Frame / Watermark**.

## [v0.9.82]
### Fixed
- **PDF compression presets & target-size (`pdf_studio.py`)** — Replaced invalid `doc.tobytes(..., image_quality=...)` kwarg with PyMuPDF `doc.rewrite_images(dpi_target=dpi, quality=q)` before `doc.tobytes(garbage=4, deflate=True, clean=True)`, fixing `test_pdf_cli.py` and `test_pdf_studio.py` failures from `v0.9.80-pdf-compress-presets` & `v0.9.81-opus-audio`.

### Docs
- Updated `troubleshoot_assist.md` with pattern #13.

## [v0.9.79]
### Fixed
- **Batch Rename modal compile fix (`files_modals.rs`)** — Moved `chip_name`/`chip_n`/`chip_n3`/`chip_date`/`chip_ext`/`pattern_hint` into `FilesBatchRenameModal` and removed unused copies from `files.rs` (`E0425`).
- **Android Back navigation route sync (`shell.rs`)** — Switched `current_route()` to `use_reactive(&current_route, ...)` (`E0618`).
- **Office preview unit test (`test_office_preview.py`)** — Accept `rect` or `text` shape classification for PPTX `roundRect` text elements.
- **Warning cleanup (`media.rs`)** — Removed 3 unused imports left after Slice 4.

### Docs
- Updated `troubleshoot_assist.md` with CI failure patterns #10–#12.

## [v0.9.78]
### Added
- **AC3 / EAC3 5.1 stereo downmix parity** — Added `.ac3`/`.eac3` support and `?downmix=1` stereo AAC remux (`-c:v copy -c:a aac -ac 2 -b:a 192k`) across both Python (`backend/services/media.py`, `backend/routers/media.py`) and Rust core (`android/core-rs/src/media.rs`). WebView automatically routes non-native codecs like AC3/EAC3/DTS/TrueHD through the stereo downmix stream with `5.1` channel labels.

### Changed
- **Monolith split Slices 4 & 5** — Moved MediaStore/favorites/streaming helpers + `DisplayItem`/`SortBy` into `frontend/src/pages/media_helpers.rs` (`media.rs`: 5,781 → 5,594 lines) and extracted `FilesBatchRenameModal` into `frontend/src/pages/files_modals.rs` (`files.rs`: 4,587 → 4,320 lines). Zero behavior change.

## [v0.9.76]
### Changed
- **Unified top bar & `⋮` overflow menus** — Standardized header height (`54px`), padding, `38×38px` circular action buttons, `19px` `⋮` icon weight, and frosted popover menus (with Glass theme contrast) across Photos, Videos, Audio, Documents, Trash, Photo Viewer, and PDF Workbench.

## [v0.9.75]
### Changed
- **Auto-load gallery on scroll (initial 300)** — Replaced manual 200-item `Show more` tapping in **Photos**, **Videos**, and **Audio** with automatic `IntersectionObserver` + `MutationObserver` pagination (`rootMargin: 600px`). First paint renders 300 items cleanly and appends `+300` seamlessly as you scroll.

## [v0.9.73]
### Added
- **Compress (Images & PDF)** — Added a dedicated `/compress` page with a blueprint isometric vice-press icon, wired into the sidebar, Command Palette, and Home Quick Actions. Compress JPG, PNG, WebP, and HEIC images 100% offline with quality presets (`Max Quality 90%`, `Balanced 78%`, `Compact 60%`), optional target-size limits (`< 500 KB`, `< 1 MB`), and max-width resizing. Compress PDFs using the built-in local PDF optimizer with live before/after size savings.

### Fixed
- **Android ExoPlayer aspect-ratio compile error** — Replaced `PlayerView.RESIZE_MODE_*` with `AspectRatioFrameLayout.RESIZE_MODE_*` in `MainActivity.kt` (fixing `:app:compileDebugKotlin` failure from `v0.9.72-nextsteps-complete`).

### Removed
- **Performance monitor** — Completely removed `/performance` route, sidebar entry, Rust/Python backend endpoints, and parity tests to make room for **Compress**.

## [v0.9.71]
### Changed
- **Modular File Manager helpers (Slice 3)** — Extracted pure helper functions (`active_indices`, `active_pane_selection`, `upsert_job`, `submit_job`, `run_batch_preview`, `root_item`, `doc_badge_*`, `format_doc_*`, `civil_from_days`) verbatim into `frontend/src/pages/files_helpers.rs` (306 lines). Zero behavior change.

## [v0.9.70]
### Changed
- **Modular media architecture (Slice 2)** — Extracted `MediaPlayerModal`, `EqBandSlider`, and player helpers verbatim into `frontend/src/pages/media_player.rs` (5,236 lines), cutting `frontend/src/pages/media.rs` nearly in half (10,954 → 5,738 lines). Zero behavior change.

## [v0.9.69]
### Changed
- **Modular CSS architecture (Slice 1)** — Split the 21,147-line `frontend/assets/app.css` byte-for-byte into 5 balanced stylesheets (`01-base.css`, `02-media.css`, `03-studio.css`, `04-files.css`, `05-overrides.css`) loaded in exact cascade order via Dioxus `asset!()`, with `sanity-checks.yml` updated to guard every module. Zero visual or behavior change.

## [v0.9.68]
### Changed
- **CSS cleanup (Low Impact roadmap)**: removed 42 exact duplicate rule blocks and 320 superseded same-selector/same-media property declarations from `frontend/assets/app.css` (466 lines) while preserving cascade order, fallback declarations, comments, and media contexts; added a CI guard against duplicate CSS rule blocks.
- **PPTX/DOCX edge-case layout fidelity (Low Impact roadmap)**:
  - **DOCX**: linearize Office Math (OMML) equations (fractions, scripts, radicals, n-ary operators, delimiters, functions, accents, matrices) into readable Cambria Math runs, collect inline runs nested in hyperlinks/insertions/SDTs, and render nested table content with `↳` markers.
  - **PPTX**: extract SmartArt diagram text (`ppt/diagrams/*`) and chart titles/series/categories/values (`ppt/charts/*`) via slide relationships, capture inline slide equations, and preserve `bodyPr wrap="none"` plus paragraph line spacing for text layout metrics.
  - **Rust `core-rs` parity**: nested DOCX table handling, SmartArt/chart summaries, and slide wrap/line-spacing metrics; frontend Quick Look renders chart/SmartArt cards and applies wrap and line-spacing hints.
  - Added `tests/test_office_preview.py` coverage for OMML equations, nested tables, charts, SmartArt, slide equations, and layout metrics.
- Rebuilt Dioxus web bundle and bumped release version to `v0.9.68` (`versionCode 32522`).

## [v0.9.67]
### Added
- **Customizable Gesture Shortcuts** (Settings > Gesture Shortcuts): pick swipe and double-tap actions for Gallery and the Video Player, saved locally on the device (`fma_gesture_prefs`) with a **Reset Defaults** action.
- **Gallery**: choose between Next/Previous swipe or Disabled, and set double-tap to Toggle favourite, Show/hide controls, or Disabled.
- **Video Player**: choose horizontal swipe as Next/Previous video, Seek forward/back, or Disabled; vertical swipe as Volume & brightness, Volume only, Brightness only, or Disabled; and double-tap as Toggle fullscreen, Play/Pause, Seek ±10s / Play/Pause, or Disabled.
- Updated the in-app Touch & Gesture reference to mention customizable double-tap actions.

### Changed
- Rebuilt Dioxus web bundle and bumped release version to `v0.9.67` (`versionCode 32521`).

## [v0.9.66]
### Added
- **Offline OCR-to-Search** (Quick Look / File Manager): one-tap **Extract text to Vault (OCR)** action in the top bar and overflow menu for PDFs and scanned images (PNG, JPG, WEBP, BMP, TIFF, GIF).
- Extracted text is saved locally as a Markdown Vault note (`OCR_<source>.md`, with numeric suffixes on name collisions) containing the source path and OCR text so it is immediately searchable via Vault and global `Ctrl+K` search.
- Quick Look shows an inline OCR status banner with progress, errors, saved note path, and an **Open note** action that jumps straight to the note in Vault.
- Reuses existing on-device OCR endpoint `POST /api/pdf/ocr` and Vault creation endpoints with no cloud upload and no new backend route.

### Changed
- Rebuilt Dioxus web bundle and bumped release version to `v0.9.66` (`versionCode 32520`).

## [v0.9.65]
### Changed
- **Future Work sticky note redesign** (Roadmap): centered, larger yellow note with layered paper edges, butter-yellow gradient with ruled lines, glossy folded corner, richer typography, and a soft hover lift, while keeping the red pushpin and gentle sway animation.
- Rebuilt Dioxus web bundle and bumped release version to `v0.9.65` (`versionCode 32519`).

## [v0.9.64]
### Added
- **Quick Share Drop-Zone** (File Manager): select files and tap **Quick Share**, use the header **Quick Share** file picker, or drag/drop files anywhere in File Manager to generate an instant LAN QR/PIN download card.
- New local-only endpoint `POST /api/fs/quick-share` stages explicit file paths into `uploads` and opens an existing Wi-Fi Transfer session (`staged` files attached); Python + Rust (`core-rs`) parity.
- Drag/drop uploads create a transfer session and upload dropped files through the existing `/api/transfer/{id}/upload` flow; the QR modal is shared by Quick Share and File Shelf transfers.

### Security
- Quick Share rejects empty/relative/traversal paths, missing files, directories and batches over 25 files; uploads remain bounded by the existing 512 MiB transfer limit and sessions stay PIN/token protected.
- Endpoint is local-only and blocked by the LAN privacy guard for remote clients.

### Changed
- Rebuilt Dioxus web bundle and released version bump to `v0.9.64` (`versionCode 32518`).

## [v0.9.63]
### Fixed
- **Video Player swipe left/right switches videos** — Swiping left now plays the **next** video (stops at `"Last video"`), and swiping right plays the **previous** video (stops at `"First video"`), matching Photo Viewer behavior. Single taps left/right still jump `« 10s` / `10s »` and vertical drags control brightness/volume.

## [v0.9.62]
### Added
- **DOCX/PPTX/TXT page-1 thumbnails** (Low Impact roadmap):
  - Backend: `_render_text_thumbnail()` renders `.txt`/`.md`/`.rtf` to JPEG via Pillow
  - Backend: `_render_document_thumbnail()` converts `.docx`/`.pptx` to PDF (LibreOffice/Word) then renders page 1 via PyMuPDF
  - Backend: `GET /api/fs/thumbnail?path=` now serves document thumbnails with disk cache (THUMB_VERSION v2)
  - Frontend: `files.rs` renders document thumbnails instead of format badges for `.docx`/`.pptx`/`.txt`/`.md`
- **Inline `document::eval(...)` cleanup** (Low Impact roadmap):
  - New `frontend/src/components/js_bridge.rs` with typed JS bridge helpers
  - Helpers: `player_toggle`, `player_seek`, `set_player_volume`, `player_mute_toggle`,
    `player_screenshot`, `print_page`, `sleep`, `click_element`, `open_new_tab`, `set_orientation`
  - Migrated ~15 repeated `document::eval` patterns in `media.rs` to the helpers

## [v0.9.61]
### Added
- **Performance Phase 3 — Android Detailed Mode** (read-only, no root):
  - `GET /api/performance/ports` — listening TCP/UDP ports via `/proc/net/tcp` + `/proc/net/udp`, with inode→PID resolution through `/proc/*/fd/`.
  - `GET /api/performance/locks?path=` — processes holding a file via `/proc/*/fd/` symlink scan.
  - `GET /api/performance/startup` — honest Android PackageManager notice (not available in core-rs).
- Frontend `Overview | Ports | File Locks | Startup` tabs render on all platforms; backend `supported` flag gates data.
- Rust unit tests for hex IP conversion, startup-apps unsupported state, and file-lock missing-path handling.
- Routes registered in Android Axum server (`server.rs`).

## [v0.9.60]
### Added
- **Performance Phase 2 — Windows deep tools** (read-only, no admin/UAC):
  - `GET /api/performance/ports` — listening TCP/UDP ports with address, PID, process name and exe path (`GetExtendedTcpTable` / `GetExtendedUdpTable`).
  - `GET /api/performance/locks?path=` — processes holding a file via Windows Restart Manager, with an honest "no locks found" state.
  - `GET /api/performance/startup` — registry Run/RunOnce and Startup-folder entries grouped by user/system with best-effort enabled/disabled status.
- **Performance page UI**: `Overview | Ports | File Locks | Startup` tabs. Ports/startup load on demand with refresh and filter; File Locks has a path input. Non-Windows shows an honest Windows-only notice.
- Python + Rust implementations, local-only/LAN-lock guarded, bounded rows and timeouts, Python + Rust tests.

## [v0.9.59]
### Fixed
- **True full-screen Photo Viewer** — Collapsed hidden top/bottom/filmstrip chrome (`display: none`) in immersive mode and expanded `.gv-stage` to full `100vw × 100dvh` so tapped photos fill the entire screen instead of 3/4.

## [v0.9.58]
### Improved
- **File Manager theme sync** — Synced File Manager header, list, and buttons cleanly across **Light**, **Dark**, and frosted **Glass** themes (instead of hardcoded dark black).
- **Simplified 3-theme selector** — Removed the near-duplicate **Flux** theme; cycle is now **Light → Dark → Glass** (any saved `"flux"` preference auto-migrates to **Dark**).

### Fixed
- **Silky video swipe-to-seek** — Switched horizontal seek swipes to preview live during drag (`pendingSeekTime`) and commit `currentTime` once on release (no more 60×/sec seek thrashing), added `pointer-events: none` on `.player-video`, and made `touchstart` non-passive so Android WebView stops hijacking swipes.

## [v0.9.57]
### Added
- **Random dotted geometric loaders** — Added 4 lightweight ExpoKit-style inline SVG/CSS loaders (**Sphere**, **Infinity `∞`**, **5-Petal Star**, **Isometric Cube**) chosen randomly on mount for **Photos / Videos / Audio** and **Documents** loading states.

### Improved
- **File Manager full-screen dark polish** — Matched header and list backgrounds cleanly to solid `#0b0f16`, removed the bottom empty gap by expanding to full `100dvh`, and increased folder/file row icons to `30×30px`.

### Fixed
- **Photo Viewer bottom bar overlap** — Hid the floating **Photos | Albums | Create** bottom bar whenever a photo is opened full-screen so Heart / Trash buttons are unobstructed.
- **Glass theme Quick File Convert contrast** — Styled `.home-quick-convert-card` with the same frosted dark-blue glass surface and crisp white text as **Home Storage** & **Recent Files**.
- **Android Back button (`<|`) navigation** — Back now steps cleanly through modals, **Video Player**, **Photo Viewer**, **File Manager** (`+` menu → tools/search → Quick Look → Documents → parent folder → Home), **Local Media** overlays, and sub-routes before ever exiting the app.

## [v0.9.56]
### Feat - Performance Phase 1 (Cross-platform Live Task Manager)
- **Live Performance page** - new **Performance** sidebar entry (replacing the upcoming preview popup) at `/performance` with polished CPU, memory, network, drive and battery/thermal cards, rolling sparklines, 2-second auto-refresh, pause/resume and manual refresh.
- **Read-only snapshot API** - new `GET /api/performance/snapshot` (Python + Rust parity), local-only and LAN-lock guarded. Windows uses direct Win32 APIs (`GetSystemTimes`, `GlobalMemoryStatusEx`, fixed-drive enumeration, `GetIfTable2`, `GetSystemPowerStatus`); Android/Linux reads `/proc`, `statvfs`, power-supply and thermal sysfs.
- **Zero extra dependencies or permissions** - no third-party monitoring packages, admin prompt or background service; CPU/network rates are derived from delta sampling between polls, and unavailable sensors are reported honestly as null.
- **Tests** - Python parser/endpoint/LAN-lock tests (`tests/test_performance.py`) and Rust unit tests cover `/proc` parsers, delta rate math and cross-platform snapshot parity.

## [v0.9.55]
### Feat - Cleaner Phase 2 (Windows Safe Leftover Cleaner)
- **Read-only leftover scan** - new `GET /api/cleaner/leftovers` endpoint (Python + Rust parity) reads Windows Uninstall registry entries and compares direct children of `%APPDATA%`, `%LOCALAPPDATA%` and `%ProgramData%` against installed programs.
- **Review-before-delete UI** - new Cleaner **Leftovers** tab lists app-data folder/file candidates with size, reason and confidence, plus orphan uninstall registry entries shown read-only (never modified or deleted).
- **Trash-only cleanup** - dedicated `POST /api/cleaner/leftovers/delete` accepts only direct children of the allowed app-data roots, rejects protected/hidden/system/link paths, limits selection to 300 items, and always moves items to FastMojo Trash.
- **Tests** - Python regression suite (`tests/test_cleaner_leftovers.py`) and Rust unit tests cover matching, orphan detection, protected paths, traversal rejection and LAN lock blocking.

## [v0.9.54]
### Security
- **LAN lock hardening** - normalized and percent-decoded request path checks, strict Host/Origin/`Sec-Fetch-Site` validation, loopback-only CORS, and host-only party/transfer creation now enforced in both Python and Rust.
- **Router-level local guards** - settings, storage, backup, updates, projectors, pickers, Vault, Convert, PDF, Media and Trash operations reject remote LAN callers unless LAN full access is enabled.
- **Bounded uploads and downloads** - media streams are capped (16 GiB) with atomic temp replacement; Convert uploads 250 MiB, PDF uploads 100 MiB and 64 files, Vault imports 25 MiB, and update downloads 512 MiB across Python and Rust.
- **Safe filesystem and archive handling** - strict filename validation, symlink-safe `safe_resolve`, direct-child Trash operations, collision-safe restores, ZIP entry/total caps, ENEX DTD/entity rejection, and PDF form/item limits.

## [v0.9.53]
### Added
- **Cleaner Phase 1 - Space Analyzer** - new sidebar **Cleaner** page with folder-size breakdown, largest files, empty folders, a junk-candidate summary (APKs, archives, installers, temp files and screen recordings) and a duplicate finder using size grouping plus partial/full SHA-256 fingerprints.
- **Review-before-delete cleanup** - select folders, files, empty folders or duplicate extras and move them to FastMojo Trash through the existing `/api/fs/delete` flow; restore anytime from Trash.
- **Cleaner API parity** - added `GET /api/cleaner/scan` and `GET /api/cleaner/duplicates` to both the Python FastAPI backend and the native Rust `core-rs` server, local-only and bounded with scan limits.
- **Command palette entry** - jump straight to **Cleaner / Space Analyzer** with `Ctrl+K`.

### Improved
- **Cleaner sidebar entry** - replaced the **Soon** preview button with a live route to `/cleaner`; the Performance preview popup remains.

## [v0.9.52]
### Added
- **Device Favourites sync (Android 11+)** - Gallery, lightbox viewer and Video Player favourites now read/write MediaStore `IS_FAVORITE`, merging device favourites into **Favourites** while keeping `localStorage` as fallback.
- **Android Recently deleted in Trash** - Trash now lists MediaStore-trashed photos, videos and audio under **On this device** and restores them through the system confirmation dialog.
- **Native notification cover art** - ExoPlayer notifications and MediaSession show embedded song artwork for local audio instead of the app logo.

### Fixed
- **Trash / MediaStore drift** - Deleting, restoring and permanently removing FastMojo Trash items now triggers `MediaScannerConnection.scanFile()` so Gallery apps drop stale thumbnails.
- **Trash without All Files Access** - When raw delete is denied on Android 11+, FastMojo opens the `MediaStore.createTrashRequest()` confirmation flow instead.
- **Native audio queue cap** - Removed the 500-track limit when forwarding the playback queue to Android ExoPlayer.

## [v0.9.51]
### Added
- **File Manager folder item counts** - `FsEntry` now includes `child_count` on both Rust and Python list APIs (plus archive/NAS entries), and mobile folder rows show `N items | Size | DD/MM/YYYY`.

### Fixed
- **File Manager `+` → Add files** - Wired a dedicated hidden file input inside `files.rs` that uploads selected files to the Uploads folder and opens it, so the action works reliably on every File Manager subview.

### Improved
- **Cleaner builds & CI** - Removed all frontend compiler warnings and bumped `actions/checkout` and `actions/setup-python` to v7 to clear Node 20 deprecation warnings.

## [v0.9.50]
### Fixed
- **Desktop PDF viewer blurry pages** - Removed the global full-width PDF sheet stretch on desktop (kept edge-to-edge only on mobile) and scaled rendered pages by device pixel ratio so pages stay crisp at fit-width and zoom levels.
- **PDF Workbench Back button** - Added a top-bar Back button that closes the full-screen PDF view (or returns Home when no PDF is open).
- **Desktop File Manager header** - Restored the circular Back button on desktop as well as mobile since the global topbar is hidden on the Files route.

## [v0.9.49]
### Fixed
- **Mobile File Manager overlapping rows** - Increased mobile Details/List row heights (`56px`) in virtualization and CSS so the second metadata line (`Size | DD/MM/YYYY`) no longer overlaps the next folder row, and clipped row overflow cleanly.

## [v0.9.48]
### Added
- **Photos | Albums | Create bottom bar & smart Albums view** — Browse pinned smart albums (**Recent**, **Camera**, **Videos**, **Screenshots**, **Favourites**) plus **More albums** grouped automatically from device folders.
- **5-button Media multi-select pill & More popover** — Long-press in Photos/Videos/Audio now shows **Share**, **Favourite**, **Create**, **Delete**, and **More** (**Move to album**, **Copy to album**, **Adjust date & time**, **Create GIF**, **Convert to PDF**, **Set as private**).
- **Video Player Favourite shortcut** — Added a heart button right next to **1X** speed to favourite videos straight into **Albums → Favourites**, and removed the extra square fullscreen button next to **Fit**.

### Improved
- **Clean File Manager mobile header & 2-line rows** — Removed the global search topbar on File Manager; added `←` Back, `+` (**New folder** / **Add files**), Search, and `⋮` buttons, and formatted mobile rows as `Name` with `Size | DD/MM/YYYY` underneath while keeping theme icons.

### Fixed
- **Video left/right swipe-to-seek** — Added `touch-action: none` on `.player-video` and dedicated `touchmove` (`passive: false`) handling with `preventDefault()` so Android WebView no longer cancels horizontal seek swipes.
- **PPTX blank green slide bug** — Fixed inherited slide placeholder text being dropped when `<a:ext>` is omitted, kept `bg_image` in master/layout backdrops, and added a fallback text overlay card so slides never render blank.
- **PPT/PPTX filter completeness** — Raised Documents scan limit (`1000` → `3000`), merged dedicated `ext:ppt ext:pptx ext:odp ext:pps ext:ppsx ext:pptm` searches on load & refresh, and added comma-split support to `ext:` queries.
- **PDF Workbench full-screen continuous scroll** — Raised `.acrobat-shell.has-open-pdf` above the global search topbar and stopped flex column shrinking so every PDF page renders at full readable height and scrolls smoothly.
- **Persistent Favourites** — Loaded `fma_gallery_favs` from `localStorage` on startup and saved toggles from the single-photo viewer as well as multi-select and Video Player.

## [v0.9.47]
### Added
- **Upcoming Cleaner & Performance sidebar entries** — Added **Cleaner** (TreeSize + Revo-inspired space/leftover cleaner) and **Performance** (cross-platform Rust Task Manager inspired by `RustWTM` and `android-rust-taskmanager`) with **Soon** badges and tap-to-open preview popups.

### Improved
- **Cleaner sidebar grouping** — Moved **Settings** to the lower utility section alongside **Guide**, **Future Work**, and **About**.

## [v0.9.46]
### Added
- **Native ExoPlayer background audio on Android** — Music playback now runs inside the foreground `StreamingService` so songs keep playing even if you swipe the app away from Recents, with lock-screen & notification Play/Pause, Seek, Previous, Next, auto-advance, audio focus, and headphone-unplug pause.
- **Per-item permanent delete in Trash** — Selecting items in **Trash** now shows **Delete (N)** to permanently remove only the selected files instead of emptying everything.
- **PDF page-1 thumbnails in Documents** — PDF files in the **Documents** view now show real page-1 previews with graceful fallback to the red **PDF** badge.
- **Inline PDF preview in Converted & Recent Files** — Tapping a PDF inside **Converted** or Home **Recent Files** now opens an inline PDF preview instead of only a Download/Open card.

### Improved
- **Curved Undo / Redo arrows** — Replaced `<` / `>` chevrons on File Manager Undo/Redo buttons with clear curved arrow icons.

### Fixed
- **Windows Python PPTX template backgrounds** — Added `<p:bg><a:blipFill>` background image extraction across master/layout and slide loops to match Android Rust preview parity.

## [v0.9.45]
### Added
- **Blueprint isometric Quick Actions icons** — Upgraded all 5 Home Quick Actions cards (**Play Media**, **Convert & PDF**, **Open Vault**, **File Manager**, **Sync Server**) with crisp wireframe isometric icons.
- **PPTX template background images** — Slides now display full-bleed design/template background images inherited from masters and layouts behind slide content.

### Improved
- **Full-screen scrolling PDF Workbench** — Opening a PDF in Workbench now launches as a full-screen dedicated page defaulting to continuous vertical scroll across all pages.
- **Handcrafted sticky-note Future Work** — Redesigned pinned yellow notes with true square proportion, faint ruled lines, curled bottom corner, `UP NEXT` pill, and 3D glossy red pushpin.
- **Cleaner Home & About** — Moved the **Welcome to FastMojo** banner and full emblem from Home to **About** so Home opens directly on Storage.

### Fixed
- **DOCX table bleed & mobile images** — Gave tables a solid opaque background with wrapping cells so background text no longer bleeds through, and stacked embedded figures cleanly at full width on mobile.
- **PPTX table parsing & display** — Captured text inside table cells reliably and rendered crisp white slide tables with bold headers and wrapped cells right beneath each slide.

## [v0.9.44]
### Fixed
- **Video horizontal swipe-to-seek** — Swiping left/right on a video now smoothly scrubs through playback (with live HUD time readout) instead of triggering the tap `±10s` jump.
- **Home Recent Files tap-to-view** — Tapping any item under **Recent Files** now opens a full-screen preview modal.
- **Documents selection mode & back navigation** — Fixed the evenly spaced `Cancel | N selected | Select all` header, raised the floating frosted **Delete** pill above all overlays, and made mobile Back return straight to **Home** (instead of File Manager).
- **File Manager edge-to-edge layout** — Removed the outer side/top padding gutters around File Manager so the full screen width is used cleanly.

### Improved
- **2-column mobile Quick Actions** — Quick Actions on Home now use a compact 2-column grid matching the Photos/Videos tiles above.
- **Distinct sidebar Guide & About icons** — Gave **Guide** its own document icon so it no longer shares the info icon with **About**.
- **Clearer sidebar Theme label** — Shows the active mode live (`Theme: Light`, `Theme: Dark`, `Theme: Flux`, `Theme: Glass`).

## [v0.9.43]
### Added
- **Long-press multi-select everywhere** — Long-press any item in **Photos, Videos, Audio, Documents, and Converted** to select multiple files with visible checkboxes, a top `Cancel | N selected | Select all` bar, floating frosted **Delete** pill, and confirmation sheet.
- **Scanned & converted docs in Documents** — Recently scanned PDFs and converted documents now automatically appear at the top of the **Documents** section alongside device files.

### Fixed
- **Trash single clean header** — Actually removed the global search bar header on Trash so **Recently deleted** (`<` · Title + count/size · `⋮` menu) renders cleanly at the top with no overlapping bar.

### Improved
- **Cleaner File & PDF Studio header** — Removed redundant green status pills (`PDF ↔ Word`, `PDF Editor`, `Offline OCR`, `FFmpeg`) below the description.
- **Balanced mobile File Manager fonts** — Restored previous crisp font sizes (`0.96rem` names, `0.86rem` sizes) while keeping the edge-to-edge full-width layout.

## [v0.9.42]
### Added
- **File Manager selection checkboxes** — Every row in Details and List views now displays a right-side checkbox when selection mode is active so you can easily tick or untick multiple files.
- **Trash `⋮` menu & Properties sheet** — Single clean `⋮` button with **Select** (multi-select checkboxes), **Properties** (item count & total size breakdown for Photos, Videos, Audio, Folders, and Other files), and **Refresh**.
- **Animated sticky-note Future Work** — Open roadmap items now appear as pinned yellow sticky notes with a subtle pushpin sway animation.

### Improved
- **Full-width mobile File Manager** — Removed the outer card border and margins so File Manager spans edge-to-edge and full height with larger, easier-to-read fonts and icons.
- **Single full-screen Trash header** — Removed the duplicate search bar header on Trash so **Recently deleted** sits cleanly at the top on one line.

### Fixed
- **PPTX text clipping** — Wrapped slide text boxes no longer clip lines at the bottom (`overflow: visible`) and negative-offset titles no longer cut off on the left edge.
- **Quieter Trash deletion** — Removed the redundant green `Moved ... to Trash` toast after confirming deletion (error toasts still show if a delete fails).

## [v0.9.41]
### Added
- **Redesigned Recently Deleted / Trash** — Clean 4-column thumbnail grid with days-remaining pills, long-press multi-select (`Cancel` | `N selected` | `Select all`), floating frosted **Restore / Delete all** bar, and confirmation sheet.
- **Immersive full-screen photo viewer** — Tap any photo to hide the header, bottom filmstrip, and action bar; tap again to bring them back. Swipe left/right works in both modes.
- **File Manager long-press & floating selection bar** — Long-press any item to multi-select with haptic feedback, top `Cancel | N selected | Select all` bar, bottom frosted **Copy / Move / Shelf / Delete / More** pill (`Rename`, `Batch Rename`, `Quick Look`, `Paste`, `Extract`).
- **Search inside documents** — Plain search queries now also match text inside documents (without typing `content:`), showing filename hits first followed by content matches.
- **Bigger Videos grid** — Clean square video thumbnails with small bottom-left duration pills.
- **Full photo details** — The Info (`i`) panel now also displays file format and full path alongside name, resolution, size, and date.

### Fixed
- **Background audio playback** — Pressing Back or Home while music is playing now keeps the song alive in the background instead of closing the player.
- **Delete moves items to Trash** — Deleting from the Photo/Gallery Viewer or Media Player now moves real files to Trash (instead of only hiding them from view) with a frosted bottom-sheet confirmation popup.
- **Update modal app logo** — Enlarged the logo to `56×56px` so it fills its frame crisply.

## [v0.9.40]
### Added
- **Trash tile on Home** — Added a Recycle Bin shortcut right next to Notes showing item count and total size.
- **Audio view modes & shared Sort menu** — Switch between **Grid view** (3-column cards), **Waterfall** (2-column cards with format badges), and **List view**, plus a new **Sort** menu (`Date modified`, `Size`, `Filename`, `Type`, ascending/descending) shared across Audio, Video, Photos, Gallery, and Folders.
- **List-style search results** — Searching inside Audio, Video, Photos, Gallery, or Folders now displays results in a clean list with cover/icon and filename.

### Fixed
- **Audio prev/next buttons** — Stepping forward and backward now cycles through the full song list when playing from the Audio timeline view.
- **Closing a song stays in Audio** — Closing or minimizing the music player keeps you in the Audio section instead of jumping back to Play Media.
- **Consistent sorting across views** — Switching between Grid, Waterfall, and List (or swiping photos) now preserves your selected sort order.
- **Spinning vinyl disc animation** — Replaced the vertical flipping ring with a flat disc spinning smoothly inside the turntable's perspective.
- **Home Recent Files & Quick Convert overflow** — Fixed long converted filenames pushing the bottom two cards out past the phone screen edge.

## [v0.9.39]
- **Feature — Trash / Recycle Bin:** Added a dedicated **Trash** page (linked from File Manager `⋮ → Create & Organize` and `Ctrl+K`) to view deleted items, restore individual files, or empty trash on both Android and Windows.
- **Feature — Dedicated Converted Files Page:** Home's **Converted** tile now opens its own full-screen **Converted Files** page with search, item count, total size, **ZIP All**, tap-to-preview, download, and delete.
- **Feature — Animated Blueprint Music Player:** Default blueprint vinyl now spins smoothly with cartoon music notes (`♪`, `♫`, `♩`) floating upward while a song plays (pauses automatically when paused).
- **Bug Fix — Real Album Covers Only:** Songs without embedded artwork no longer show random photos from the same folder; songs with embedded covers now display their real artwork cleanly inside the Music Player and mini-player (no over-zooming/cropping).
- **Bug Fix — Music Player Previous / Next:** Switching tracks via Previous or Next now cleanly reloads and immediately plays the selected song.
- **Improvement — Conversion History Tap-to-Preview:** Tapping any converted output opens it directly in a full-screen preview (images, video, audio, or download card).
- **Bug Fix — Mobile UI Polish:** Fixed File Manager action bar squishing on large folders, un-clipped the radial conversion wheel center label with stronger background blur, and eliminated mobile Dropzone & History row right-edge overflows.

## [v0.9.38]
- **Feature — Default Blueprint Music Cover Art:** Songs without embedded album artwork now display a crisp blueprint vinyl turntable illustration across Gallery, Media Library, full Music Player, and the mini-player bar.
- **Feature — Real DOCX Page Breaks in Print Layout:** Word documents now split into separate white pages using real page breaks, section breaks, and Word's saved page endings with `Page X / Y` indicators.
- **Bug Fix — Android Native Printing:** **`⋮ → Print`** now opens Android's real Print / Save-as-PDF dialog (streaming original vector PDFs directly).
- **Bug Fix — Desktop Documents & Audio Discovery:** Fixed Desktop Documents only showing `.md`/`.txt` files (now shows PDF, DOCX, PPTX, XLSX, and more) and expanded Desktop Audio/Video scanning to include Downloads, Desktop, Documents, and OneDrive.
- **Improvement — Mobile File Manager Actions & Search:** Selecting any file now reveals Rename, Copy, Cut, Paste, Delete, Quick Look & Shelf on phones; added pull-to-refresh with subtle haptic buzz and a **`Search This Folder`** toggle inside **`⋮ → Quick Folders & Tabs`**.
- **Improvement — Full-Screen Photo Preview from File Manager:** Opening photos in File Manager now uses the full-screen dark viewer with zoom, share, download, and file details.
- **Bug Fix — Mobile Convert Studio & Radial Wheel:** Fixed right-edge overflows across Converter, Scan-to-PDF, and PDF Workbench, and scaled the radial conversion wheel cleanly to fit phones with a blurred scrim.
- **Bug Fix — PPTX Auto-Fit & Swipe:** Added `normAutofit` font scaling to prevent dense text clipping and horizontal swipe left/right to jump between slides.
- **Bug Fix — Glass Theme Contrast:** Fixed washed-out white text on the Home Storage card & tiles in Glass theme.

## [v0.9.37]
- **Feature — Dedicated About Page:** Separated **About** from **Guide** and added it to the menu bar with project overview, AGPL-3.0 open-source license details, and contribution links.
- **Improvement — Mobile File Manager:** Moved the item count next to **File Manager** at the top, expanded the folder list to fill the full phone height, and increased row readability.
- **Bug Fix — Smart Back Navigation:** Pressing Android back (`<|`) or top-left `<` inside File Manager now closes open sheets/previews and steps back through folders before returning to Home.
- **Improvement — Full-Screen Desktop Gallery:** Gallery, Photos, Videos, Audio, and Folders now open full-screen edge-to-edge on desktop instead of a small centered box.
- **Improvement — Cleaner Update Dialog:** Uses the FastMojoApp logo, removes green badge styling, and trims unnecessary download helper text.
- **Bug Fix — PPTX Slide Layout Parity:** Fixed inline text-run wrapping (numbered lists like `1. Abstract` stay on one line), fixed bold leaking across list items, and added support for grouped slide shapes.

## [v0.9.36]
- **Feature — Live Folder Sizes:** Folders now calculate and display their real size in the background without slowing down browsing.
- **Improvement — Cleaner Mobile File Manager:** Shows a clean 2-column **Name + Size** view on phones.
- **Improvement — Mobile Tools Bottom Sheet:** Tapping **`⋮`** in File Manager now opens a clean slide-up menu with 4 collapsible categories (**Create & Organize**, **Storage & Path**, **View & Options**, **Quick Folders & Tabs**) instead of expanding all toolbars.
- **Feature — Original Fonts & Rich Text in PPTX & DOCX:** Presentations and Word documents now preserve original fonts, mixed sizes, colors, bold, italic, and underline within the same box or paragraph (both Android and Windows).
- **Bug Fix — PPTX Slide Preview:** Moved the slide number badge from top-right to bottom-left so it no longer covers logos, restored numbered & bulleted lists, fixed missing line breaks, and tightened line spacing to prevent text clipping.

## [v0.9.35]
- **Natural Sorting**: Added `natural_cmp` (`ep1, ep2, ep10`) across Media folders/items (`media_helpers.rs`), File Manager backend (`fs_manager.rs`), and Documents name sort (`files.rs`).
- **Storage Analyzer ("Largest Files")**: Added **Top 15 Largest Files (`> 10 MB`)** inside the Home **Storage → Manage >** modal (`home.rs`) with size pill, path, and one-tap jump to File Manager.
- **Android SD Card / USB OTG Auto-Detection**: Automatically scans `/storage/<volume-id>` (skipping `emulated`, `self`, `obb`) in `fs_manager.rs` so removable SD cards & USB OTG drives appear in both Home Drives modal and File Manager Drives.

## [v0.9.34]
- **Custom PPTX Slide Engine (Phases 1–3, Android Rust + Windows Python Parity)**:
  - **Phase 1 — Slide Canvas**: Exact `(x, y, w, h)` positioned `text`, `rect`, and `image` elements (`ppt/presentation.xml` `<p:sldSz>` EMU → px) with proportional `container-type: inline-size` & `cqw` scaling.
  - **Phase 2 — Theme Colors, Shapes & Tables**: Resolved `ppt/theme/theme1.xml` `<a:schemeClr>` palette, preset shapes (`roundRect`, `ellipse`, `rect`), and inline `<a:tbl>` slide tables.
  - **Phase 3 — Master & Layout Inheritance**: Inherited `bg_color` and cached static branding logos/headers/bars from `slideLayout` → `slideMaster` behind every slide (`0` new deps, `0 MB` APK bloat).

## [v0.9.33]
- **Offline Vector PDF Viewer (`PDF.js` 3.11.174, Apache-2.0)**: Bundled Mozilla `pdf.min.js` + `pdf.worker.min.js` locally (~1.4 MB, 100% offline) and added `frontend/assets/pdf_viewer.js`. `FsQuickLook` now renders crisp `devicePixelRatio × zoom` vector canvases directly from `/api/fs/raw` with lazy `IntersectionObserver` scrolling — **zero zoom blur** on both Android WebView and Windows Desktop, and clean memory disposal on close.

## [v0.9.32]
- **Thumbnail Disk Cache LRU Cap**: Added `prune_thumb_cache_lru` (`64 MB` / `400` files max, oldest-modified eviction) in `android/core-rs/src/fs_manager.rs` so heavy usage never bloats device storage.
- **Zero Rust Core Warnings**: Fixed `unused_mut` in `fs_index.rs` (Linux/Android) and removed unused `StdMutex` import & redundant `mut` in `fs_jobs.rs`.
- **Mobile PDF Workbench Polish**: Added full-width non-blocking `.toast-viewport`, horizontal-scrollable `.acrobat-top-bar`, and touch-scrollable `.acrobat-canvas` on phones.

## [v0.9.31]
- **Unified Global Search (`Ctrl+K` / Search Bar)**: Extended the Command Palette in `shell.rs` to search **device files & documents** (`fs_search`, 12 hits) in parallel with **Vault notes** and **Commands**, opening matched files straight inside File Manager.

## [v0.9.30]
- **Binary PDF Page Route**: Replaced `fs_fetch_bytes` + 25× multipart base64 PDF upload/render loop in `FsQuickLook` with lazy binary `GET /api/fs/pdf-info` and `GET /api/fs/pdf-page?path=...&page=N&scale=1.5` (`image/png`, `Cache-Control: private, max-age=300`) across Android Rust `core-rs` (PDFium) and desktop Python (`fitz`).
- **Modular Split (Phase 1)**: Extracted 279 lines of pure formatting, sorting, and preference helpers from `frontend/src/pages/media.rs` into `frontend/src/pages/media_helpers.rs`.
- **CI Sanity Guard**: Added `.github/workflows/sanity-checks.yml` (version parity, CSS regression guard, format-string guard, Python syntax check).

## [v0.9.29]
- **Local Diagnostics Log (Settings)**: Added a 200-entry in-memory session ring-buffer in `ToastState` and a **Diagnostics Log** card in Settings with **Copy Log**, **Clear**, and color-coded newest-first event viewer (`ERROR` / `OK` / `INFO`, never uploaded).

## [v0.9.28]
- **Desktop File Manager Cleanup**: Made the 8-button File Manager action bar contextual (hidden when 0 items selected & clipboard empty, appears as a sleek elevated card when active) and hid the duplicate raw `Go` address bar on desktop behind a **Path** toggle button (saves ~44px).

## [v0.9.27]
- **Gallery Pagination (10k+ Photos)**: Capped initial Gallery render to **200 tiles** with a **Show more (`shown / total`)** button (+200 per tap) in `media.rs`, cutting DOM load & RAM on large photo libraries while keeping full Lightbox swipe order.
- **Cached Binary Office Media Route**: Replaced inline base64 JSON image blobs for DOCX/PPTX with lazy binary `GET /api/fs/office-media?path=...&entry=...` (`Cache-Control: private, max-age=300`, `word/media/*` & `ppt/media/*`, 2 MB cap) in both Android Rust `core-rs` and desktop Python.
- **Roadmap**: Added `ROADMAP.md` tracking PM, CTO, and CEO goals on the `v0.9.x` → `v1.0.0` release train.

## [v0.9.26]
- **Mobile File Manager Cleanup**: Collapsed all 8 stacked toolbar rows behind a circular **`⋮` Tools** button on mobile (`≤ 768px`, desktop untouched) so the folder/file list fills ~85% of the screen with taller 52px rows.
- **Home Storage Manage → Drives Modal**: Replaced the Settings redirect on **Manage >** with an in-place **Drives & Storage** modal showing Internal Storage, SD Card, PC drives, and CasaOS with used/total bars and free space.
- **DOCX & PPTX Embedded Images & Links (Option A)**: Extracted `word/media/*` & `ppt/slides/_rels/*` images (logos/photos/diagrams) and clickable external hyperlinks in both Android Rust `core-rs` and desktop Python (`0` new deps).
- **DOCX Print Layout Toggle**: Added Google Docs–style **Print layout (page view) / Web layout** toggle inside the `⋮` menu.
- **Portrait Lock & Video Rotation**: Locked app to **portrait** (`AndroidManifest.xml`), allowing rotation only during ExoPlayer video playback and restoring portrait immediately on close.
- **Zoom Leak Fix**: Reset WebView pinch-zoom back to `1.0` when closing any document preview so Homepage never stays zoomed.
- **Mobile Overflow Fixes**: Fixed **Controls** (`grid-template-columns: 1fr`) and **Settings Appearance** (`Light | Dark | Flux | Glass` 2×2 grid) right-edge overflow on phones.

## [v0.9.25]
- **Video Player UI Fix**: Fixed Gallery Grid and List tap handlers in `media.rs` so tapping any **video** opens the full custom **`MediaPlayerModal`** (ExoPlayer, tracks, subtitles, gestures, lock, aspect ratio, speed, night mode) instead of the bare photo Lightbox `<video controls>`. Photos and GIFs remain in the swipeable Gallery Lightbox.

## [v0.9.24]
- **Sub-Feature Fullscreen Workspace**: Automatically hides/collapses the sidebar menu bar and hamburger toggle inside sub-features (`Media`, `Files`, `Convert`, `Vault`, `Settings`, `Guide`, `Roadmap`), keeping the `←` Back button pinned straight to **Home**.
- **Continuous PDF Scroll**: Upgraded in-app PDF reader to stream pages vertically (page 1 instant, pages `2..=25` in background with generation guard + **Load more pages** button for larger PDFs).
- **Always Full-Screen Document Reader**: Pinned `.gdoc-shell.is-fullscreen` via `position: fixed; inset: 0;` and removed the half-screen toggle from `⋮`.
- **Upgraded `⋮` Document Menu**: Added native Android **Share** (`share_external_file` via `FileProvider`), **Go to page / slide** jump input, **Copy all text**, **Copy file path**, **Dark / Light reading mode**, and **Print**.
- **PPTX Google Slides Fix**: Fixed squished slide cards (`flex: 0 0 auto; height: auto; min-height: 200px;`), moved `Slide N` pill out of text flow, added divider under titles, and raised cap `60 → 120` slides.
- **Mobile Touch & Gesture Controls**: Showed Touch & Gesture Controls (Gallery, Documents, File Manager) on mobile (`≤ 768px`) instead of PC keyboard shortcuts, and prevented keycap wrapping (`white-space: nowrap;`).

## [v0.9.23]
- **In-App Google-Style Document Reader**: Added full-screen Google Docs/Sheets/Slides/Drive-style viewer for `.pdf`, `.docx`, `.xlsx`, `.pptx`, `.csv`, `.tsv`, `.md`, and `.txt` with color-coded header badge, inline Find bar, and frosted `⋮` 3-dots menu (Find in file, Zoom, Open with app, Download, File details, Fullscreen). Backed by zero-new-dependency `GET /api/fs/office-preview` in both Android Rust `core-rs` (`zip` + `quick-xml`) and desktop Python (`zipfile` + `ElementTree`).
- **Mobile & Desktop Layout Fix**: Scoped the `v0.9.22` stacking-context rule strictly to `.app-shell > .workspace-shell` (fixing broken `position: fixed` on mobile `.sidebar` drawer, Setup Wizard, desktop `.toast-viewport`, and full-width PDF Workbench). Scoped mobile `.welcome-hero` breakout margins cleanly.
- **Desktop File Manager**: Removed extra `- var(--footer-height) - 96px` height deduction from `.fs-explorer` so File Manager fills the desktop window cleanly down to the 22px bottom padding.
- **Desktop Video Gallery**: Added missing `GET /api/media/local-thumb/{item_id}` (images directly + cached `ffmpeg` video frames), expanded `.lf-shell` to `min(1160px, 92vw)`, removed broken overflowing `alt` text, and added crisp 16:10 video cards with hover play button, duration pill, and title gradient bar.
- **PDF Workbench & Cleanup**: Fixed literal `Pages ({card_len})`, `Markups`, and `2D Measures` strings (`format!(...)`), removed green/blue version pill badges from Tutorial/Roadmap/Settings, and added GitHub contribution welcome sentence to About sections.

## [v0.9.22]
- **UI Experiment (single-block CSS in `app.css`)**: Added 8-point spacing grid (`--space-half`..`--space-8`), modular fluid type scale (`--text-xs`..`--text-display` + `--text-metric`), stronger visual hierarchy, edge-to-edge full-bleed Home hero, theme-aware layered glass surfaces (`backdrop-filter: blur(18px) saturate(160%)` + top rim highlights), and soft ambient light radial backdrop orbs.
- **Android Release Signing**: First release signed with the permanent self-signed `fastmojo-release.jks` keystore stored in GitHub Secrets (one-time uninstall/reinstall from older ephemeral-signed APKs; all future updates install cleanly in place).

## [v0.9.21]
- **Documents Cache**: Added global `DocsCacheState` context (like `HomeStatsCache`) so leaving **Documents** → Home preserves the scanned list in memory; reopening **Documents** displays cached items instantly with silent background refresh (spinner only on first load or manual Refresh).
- **CSV / TSV Inline Preview**: Added pure-Rust delimited parser and sticky-header scrollable table preview in `FsQuickLook` (first 200 rows / 256 KB) instead of falling through to Download.
- **Office Open With (Android)**: Added `open_external_file` native handler in `MainActivity.kt` + `<external-path>` in `file_paths.xml`, and wired an **"Open with app"** button in `FsQuickLook` for `.doc/.docx/.xls/.xlsx/.ppt/.pptx/.odt/.ods/.odp/.rtf/.csv/.tsv` via `FileProvider` + `Intent.ACTION_VIEW` chooser.

## [v0.9.20]
- **Jobs Icon**: Replaced the duplicate `Layers` icon on File Manager **Jobs** with a distinct minimal calendar + clock stroke icon (`IconKind::Jobs`), keeping `Layers` for the Flux theme.
- **Editorial About Section**: Rewrote the About card in plain English (BT-style) across Settings and Tutorial, removing buzzword copy while preserving the version badge, Check for Updates action, and AGPL-3.0 / GitHub links.
- **Gallery Lightbox Swipe**: Restored standard mobile gallery swipe physics — drag right→left (`dx < -30`) opens Next (blocked on last), drag left→right (`dx > 30`) opens Previous (blocked on first).
- **Mobile Black Band & Empty Space**: Switched mobile (`≤ 1100px`) scroll-container lock (`html, body, #main, .app-shell, .workspace-shell`) from `100dvh` to `height: 100%` to fix the Android 15 Chromium double-inset clipping band and phantom scroll below Quick File Convert.
- **PDF Color Accuracy**: Switched Android PDF rendering from `PdfBitmapFormat::BGR` + manual swap loop to `PdfBitmapFormat::BGRA` + `bitmap.as_image().to_rgb8()`, fixing swapped underline/highlight colors.

## [v0.9.19]
- **Home**: Moved the **All files access / Enable** bar cleanly below the clickable storage banner with `stop_propagation()` so tapping Enable never jumps into File Manager; tightened mobile Home bottom spacing (`main-content`, `home-bottom-grid`, `home-dashboard`).
- **Audio Cover Art**: Enabled embedded album art extraction (`a_` IDs) via Android `MediaMetadataRetriever.embeddedPicture` + `loadThumbnail` fallback on `/api/media/local-thumb/{item_id}` and overlaid covers on audio tiles & rows.
- **File Manager**: Single-tapping any folder now navigates straight inside it (like Android My Files & Windows Explorer); kept `Ctrl/Shift+Click` for multi-select.
- **Android Drives**: Hidden noisy system mounts (`/mnt`, `/media`, `/storage`, `/Volumes`) on Android so **Drives** shows only **Internal Storage** (desktop drives untouched).

## [v0.9.18]
- **Gallery Lightbox Swipe**: Disabled native image drag/long-press (`draggable="false"`, `pointer-events: none`, `-webkit-user-drag: none`) on Lightbox `<img>` so horizontal swipe right (next) / left (previous) fires reliably on Android WebView.
- **Documents Preview & Views**: Raised `.fs-quicklook-backdrop` (`z-index: 2600`) and `.docs-glass-menu` (`z-index: 2300`) above `.docs-overlay` (`2200`), and made Grid (3-col), Waterfall (2-col masonry), and List clearly distinct.
- **Navigation**: Switched Documents & Photos `←` Back buttons to `.replace(Route::Home {})` so old `/media` entries don't linger in history.
- **All Files Banner**: Set Android default File Manager root to `/storage/emulated/0` (`Android`, `DCIM`, `Documents`, `Download`, ...) and made the Home storage banner clickable to open it.
- **Play Local → Gallery**: Opening **Play Local** now launches straight into the flat **5-column Gallery grid** (Photos, GIFs, Videos — no folders) and removed the extra Sliders button; wired the Grid/List toggle to `lf_timeline_mode`.

## [v0.9.17]
- **Gallery Performance & Photo Tap Fix**: Eliminated massive `O(N²)` vector clone inside Gallery/List tile loops (10,452 photos previously attempted 109M struct clones per render, freezing WASM on tap). Tiles now capture only `click_id` and build the viewer list once on tap.
- **Gallery Grid**: Increased mobile Gallery layout from 3 → **5 images per row** (7 per row on desktop ≥768px).
- **Documents Search**: Fixed `type:document` in `fs_index.rs` to match **all** document extensions (`pdf, doc, docx, xls, xlsx, ppt, pptx, rtf, odt, ods, odp, csv, txt, md, markdown`) instead of only `"text"`, and raised fetch limit from `500` → `1000`.

## [v0.9.16]
- **Documents View**: Added **Waterfall** (`column-count: 2` masonry cards) to the frosted-glass View dropdown alongside Grid and List views.
- **Photos / Videos / Audio Header**: Matched the clean mobile reference header (circular `←` Back button returning straight to Home when opened from Home, title + `{N} items in total` subtitle, 3 circular icon buttons: Grid/List, Search toggle, Sort), removed the extra chip subheader bar, and kept all photos flat in the 3-column Gallery grid.
- **Gallery Lightbox Swipe**: Added `touch-action: none` on `.gv-stage`, lowered swipe threshold to `30px`, and deduped touch/pointer handlers (`swipe right → next`, `swipe left → previous`).
- **Mobile Modals**: Centered both the Default Folder Setup wizard and Update popup vertically & horizontally on mobile screens.

## [v0.9.15]
- **Gallery Lightbox / Documents z-index**: Raised `.gv-overlay` (`z-index: 2500`) and `.docs-overlay` (`z-index: 2200`) above `.lf-backdrop` (`z-index: 950`) so full-screen photos, GIFs, videos, and Documents always render on top of all headers/modals.
- **Gallery Lightbox**: Matched image/video items by both `category` and file extension, wired Lightbox into both Gallery grid and List/Grid view modes, and added `pointerdown`/`pointerup` swipe fallback alongside touch events for reliable left/right swiping on all Android WebViews & desktop.

## [v0.9.14]
- **Documents View**: Replaced broken rootless search error with a dedicated mobile File Explorer–style Documents view featuring circular `←` back button, item count subtitle, `All | PDF | DOC | XLS | PPT | TXT` pills, date-grouped rows (`size | date`), color-coded format badges, and **frosted-glass View (Grid/List) & Sort dropdown menus**.
- **Play Local / Photos**: Header now displays the active category name (`Photos`, `Videos`, `Audio`), always shows a circular `←` back button, and hides the `Search folders…` bar on category views.
- **Gallery Lightbox Viewer**: Added full-screen swipeable viewer (images, GIFs, videos) with touch swipe left/right navigation, `Today`/`Yesterday` + time header, thumbnail filmstrip scrubber, **Google Lens** floating pill (`com.google.ar.lens` intent), native **Share** sheet (WhatsApp/social apps via `content://` URI), Favorite/Edit/Remove glass pill, and Info card.

## [v0.9.13]
- **Android / Home**: Replaced misleading `"Media scan error"` for All files access with a dedicated `all_files_required` flag and a clickable **Enable** button (`request_all_files` WebMessage) that opens Android's All files access toggle directly.
- **Play Local**: Removed `+ Add Folder` and `Browse file…` chips from the Play Local search bar for a cleaner mobile layout.

## [v0.9.12]
- **Android / Images**: Fixed Rust core ID validation (`i_` prefix in `is_valid_local_folder_id`, `is_valid_local_item_id`, `is_valid_hook_media_item_id`) and image MIME handling so Photos, Screenshots, and GIFs load in Play Local instead of showing "No playable files match."
- **Android / Thumbnails**: Added native cached 320×320 JPEG thumbnail endpoint `GET /api/media/local-thumb/{item_id}` backed by `ContentResolver.loadThumbnail` / `MediaStore.*.Thumbnails` for instant Gallery thumbnails.
- **Android / Documents**: Added `MANAGE_EXTERNAL_STORAGE` with one-time non-nagging prompt so Documents (PDF/DOCX/XLSX) across `/storage/emulated/0` are visible beyond Scoped Storage.
- **Android / Updater**: Validated APK `PK` ZIP header before launch and added `pendingApkInstallPath` auto-resume on `onResume()` after enabling "Install unknown apps".
- **Windows / Updater**: Fixed truncated/corrupted Inno Setup downloads by verifying `Content-Length` exact match, PE `MZ` / APK `PK` magic bytes, `fsync`/`sync_all`, and rejecting HTML error pages before renaming `.part` → final file.

## [v0.9.11]
- **Home**: Added `HomeStatsCache` context so returning to Home shows counts instantly with no reset-to-zero flash; removed extra empty vertical space below Quick File Convert on stacked/mobile layouts.
- **Android**: Upgraded `LocalMediaBridge` Documents scan to SQL-filter `MediaStore.Files` directly (`MEDIA_TYPE_DOCUMENT` / document extensions) instead of hitting the 10k mixed-row cap.
- **Media / Play Local**: Clicking Photos, Videos, or Audio on Home now opens Play Local directly into the 3-column square thumbnail Gallery grid (grouped by date) filtered to that category, with `Folders | Photos | Videos | Audio` quick chips.

## [v0.9.10]
- **Android**: Added `MediaStore.Files` Documents bucket scan (`kind: "document"`) and real error/permission reporting in `LocalMediaBridge.kt` instead of silent `runCatching`.
- **Android**: Chained missing `READ_MEDIA_VIDEO`/`AUDIO`/`IMAGES` permission prompt on startup after notification check in `MainActivity.kt`.
- **Home**: Merged document folder counts into `Documents (N)` and added 1-line status hint when media permission is required or a MediaStore scan error occurs.
- **Play Local**: Replaced date-grouped list rows with a real 3-column square thumbnail Gallery grid (5 columns on desktop) grouped by date (`Today`, `Yesterday`, `This Week`, `This Month`, `Earlier`), fixing the Dioxus `key:` warning.

## [v0.9.09]
- **Android Image Folders & Files Fix:** Completed `"i"` (`MediaStore.Images`) support in `LocalMediaBridge.kt` (`FOLDER_ID_RE`, `ITEM_ID_RE`, `ctxListFolderItems`, `ctxOpenItemFd`, `DURATION` guard, and `WIDTH`/`HEIGHT` columns).
- **Play Local Timeline View (`By Date`):** Added toggleable date-grouped sections (`Today`, `Yesterday`, `This Week`, `This Month`, `Earlier`) in Media → Play Local.

## [v0.9.08]
- **Android Photos & Media Counts Fix:** Added runtime `READ_MEDIA_IMAGES` and `MediaStore.Images.Media.EXTERNAL_CONTENT_URI` query to `LocalMediaBridge.kt` so `Photos (N)` populates real device counts/sizes.
- **OEM Phone Storage Tier (`256 GB`):** Added `nominal_phone_total_bytes()` on Android `drive:internal` so usable `/data` (`~235 GB`) displays as full hardware tier (`256 GB`, `used = total - free`) matching phone My Files.
- **Mobile File Manager Overlap Fix:** Hid `.fs-global-status` (`Tab 1 / 1`) on `≤ 980px` so it never collides with navigation buttons.

## [v0.9.07]
- **Android In-App APK Installer:** Wired `install_apk` message handler in `MainActivity.kt` (`FileProvider` + `ACTION_VIEW` + `canRequestPackageInstalls()` check) and connected `update_modal.rs` so downloaded APKs launch the installer directly.
- **Repo Hygiene:** Ignored root `target/` and `.unslop-anything/` build/scan folders in `.gitignore`.

## [v0.9.06]
- **Open With PDF & Word:** Added Android `ACTION_VIEW` intent-filters (`application/pdf`, `.doc`, `.docx`), `MainActivity.kt` URI import handler (safe copy into `filesDir/uploads/` + route to `/convert`), and Windows `installer.iss` "Open with" registration.
- **Android MediaStore Storage Fallback:** Added `READ_MEDIA_IMAGES` and merged `api.list_local_folders()` counts/sizes into Home `Photos`/`Videos`/`Audio` tiles so Android stops showing `0`.
- **Mobile File Manager Cascade Fix:** Moved mobile `@media` overrides to the end of `app.css`, fixed `.fs-status-bar` collision, hid `.fs-status-hint`, and made drives/filters/actions/breadcrumbs single-row horizontally scrollable.

## [v0.9.05]
- **Home Storage Tile Format:** Renamed all 6 tiles to `Category (count)` with size displayed below (`Photos (N)`, `Videos (N)`, `Documents (N)`, `Audio (N)`, `Converted (N)`, `Notes (N)`).
- **Android Device Category Scan:** Added `/storage/emulated/0` (and `/sdcard` fallback) user folders (`DCIM`, `Pictures`, `Movies`, `Music`, `Documents`, `Download`, `Android/media`, etc.) so Android stops reporting `0 files on device`.
- **Accurate Disk Totals & Root Label:** Switched Storage card disk readout to SI decimal GB/TB (`format_disk_bytes`) and displays the actual root drive/volume label instead of the app install subfolder.
- **Cross-Source Category Click Handoff:** Clicking `Photos`/`Videos`/`Audio` opens Media pre-filtered to that format; clicking `Documents` opens File Manager running global `type:document` search across all sources (WhatsApp, Chrome, DCIM, etc.).
- **Isometric 3D Storage Icons:** Replaced flat glyph icons with transparent flat-shaded isometric 3D SVG icons modeled after `media player.png`.
- **Home Bottom Alignment:** Stretched `.home-bottom-grid` so Recent Files and Quick File Convert align flush with no dead empty gap below Recent Files.

## [v0.9.04]
- **Android Friendly Storage Path Fix:** Fixed package name typo `/com.fastmojoapp.app/files` → `/com.fastmojo.app/files` in `path_display.rs` so Setup Wizard & Home show `Internal storage/FastMojoApp/...`.
- **Music Player Polish:** Removed top-right blue square play badge (`.music-card-app-chip`) from expanded album-art player.
- **Mobile Home Storage Grid:** Changed `.home-storage-tiles` at `≤ 560px` from single-column to crisp **`2 × n`** side-by-side layout.
- **Mobile File Manager Layout:** Hid overlapping desktop keyboard hints (`Ctrl+T …`), made drives/tabs/filters/actions/breadcrumbs cleanly single-row horizontally scrollable, added mini-player bottom clearance, and boosted Glass search contrast.
- **Glass Theme Sky Blue:** Tuned backdrop gradient to vibrant daytime sky blue (`#007fd4` → `#0099e8` → `#2eb8f5`).

## [v0.9.03]
- **Mobile Storage Fix:** Android `fs_roots` now probes `/storage/emulated/0` (Internal Storage) directly; Media Manager shows real `Device storage` (`Used X GB / Y GB`) instead of library-only totals.
- **Future Work & Support (`/roadmap`):** White-paper checklist page added to sidebar navigation with open items and completed milestones.
- **UI Polish:** Sidebar collapse `<` changed to hamburger menu icon; **Glass** theme updated to crisp daytime sky blue with reload persistence fix.
- **Silent Windows In-App Update:** Launches Inno Setup with `/SILENT /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS`, auto-relaunches after upgrade (`installer.iss`), and adds Android `REQUEST_INSTALL_PACKAGES` permission.

## [v0.9.02]
- **PDF Studio (`storytold/pdfcraft` 10/10 Parity):**
  - Full Document Properties Inspector (PDF version, creator/producer, tagged status, form fields, OCG layers, embedded attachments, 8-flag permissions matrix, embedded font list & status).
  - Interactive OCG Layer toggles with live page re-render (`set_layer_ui_config`) and embedded attachment Open/Extract (`/api/pdf/attachment/extract`).
  - Named Undo/Redo history (`Move`, `Rotate`, `Duplicate`, `Remove`) persisting across saves.
  - Lossless `merge_pdfs` preserving nested bookmarks, links, annotations, form widgets, and collision-safe embedded attachments.
  - Reading layouts (`1P` / `2P` Two-Up Facing / `All` Continuous), bookmark search filter, PDF page labels, and thumbnail zoom slider (`50–150%`).
  - Atomic temp-file PDF writes, amber dirty-tab indicator dot (`●`), and local crash-recovery autosave (metadata only; never caches decrypted bytes).
  - XFDF annotation export/import with `inreplyto` thread metadata (`/api/pdf/xfdf/export`, `/api/pdf/xfdf/import`).
  - OCR pre-cleanup (EXIF auto-rotate, denoise, optional binarize) & suspect-word confidence scoring.
  - Accessibility (`a11y`), print preflight, orientation, and XFA detection audit (`/api/pdf/preflight`).
- **Convert Reliability & Truth-in-Advertising (`feature_scope_fix.md`):**
  - Reconciled README, frontend targets, and `/api/convert/formats` (removed invalid `.doc` and video self-targets, guarded `xlsxwriter`).
  - Cleanup of cancelled job outputs, batch ZIP includes user `.zip` outputs while excluding self from history, transient poll retries (3×), timeout auto-cancel, and cancel error toast.

## [v0.9.01]

### Added — File Manager (Arke-Inspired Phases A, B & C)
- **Async Filesystem Explorer (`fs_manager`):** Drive & root discovery, fast paginated directory listing with offline timeout handling, category counts, mkdir, rename, copy, move, delete, and LAN privacy enforcement across both Python FastAPI and Rust `core-rs`.
- **Background Job Queue & Productivity:** Parallel copy/move jobs with pause/resume/cancel, conflict resolution (`replace`/`keep both`), Recycle Bin & permanent delete, undo/redo journal, live-preview batch rename, and File Shelf staging tray (copy/move/convert/ZIP/transfer).
- **Multi-View UI & Navigation:** `Details`, `List`, `Icons`, **Columns (Miller)** view, and **Photos Timeline** view with disk-cached async image/video thumbnails, tabs, and dual-pane split view.
- **Instant Search & Virtual Archives:** Local filename index with structured filters (`type:`, `size:`, `modified:`), live scan fallback, and virtual archive browsing/extraction (`ZIP`, `TAR`, `7Z`).
- **Offline-Fast NAS/WebDAV & Home Integration:** Offline-fast NAS/WebDAV integration, transfer queue, and updated Home/Shell File Manager UX.
- Added [file_manager_implement.md](file_manager_implement.md) blueprint documenting the full module-wise design.

## [v0.9.0]

### Versioning
- **Reset to SemVer `0.x` (`v0.9.0`):** Standardized pre-1.0 semantic versioning ahead of `v1.0.0` (Windows SignPath signing & Android release keystore). Equivalent feature set to legacy `v3.2.4.55`; Android `versionCode` incremented to `32456` so existing APK installs can upgrade smoothly.

## [v3.2.4.55]

### Improved & Simplified
- **Combined Aspect Ratio Button:** Merged duplicate quick-strip and transport-bar aspect ratio buttons into one ratio chip opening the live frame Aspect Ratio Preview modal.
- **Transparent Subtitle Background:** Default subtitle background opacity set to `0%` (`transparent`) with zero black box on initial load.
- **Animated In-App Update Downloader:** Added `/api/system/download-update`, `/status`, and `/install-update` endpoints on both Python and Rust backends with an animated progress bar inside `UpdateModal` (no Edge redirect).
- **Direct Cast (No QR):** Removed QR code from normal **Cast to Device** (kept QR/OTP strictly for **Movie Party**), leaving a clean VLC-style `Find Nearby Device` flow + copyable Wi-Fi stream link.
- **Simplified Guide Page:** Rewrote all Guide sections in calm, factual language and updated version/architecture info while preserving the isometric blueprint graphic.

## [v3.2.4.54]

### Fixed & Improved
- **Instant Live Multi-Track Audio Switching:** Switched browser audio track streaming (`?live=1&t=<offset>`) to real-time `-ss` keyframe-seeked MP3 pipe streaming (`ffmpeg -f mp3 pipe:1`), fixing multi-track silence/buffering hangs on large MKVs (`DTS`, `Dolby Atmos E-AC3`, `AC3`, `TrueHD`, `AAC`), plus post-commit `use_effect` audio/video unmute synchronization and ExoPlayer `audioTrack` auto-handoff on Android.
- **Subtitle Position Raised:** Raised subtitles above bottom edge & HUD controls (`translateY(-56px)` during playback, `-96px` when bottom controls are visible).
- **SignPath Foundation CI Ready:** Added optional `signpath/github-action-submit-signing-request` signing stages + code signing policy & roles in `SECURITY.md` and `README.md`.

## [v3.2.4.53]

### Fixed & Improved
- **Real FFmpeg + FFprobe Bundling (Windows & Rust Beta):** Fixed Windows CI bundling picking up 20 KB Chocolatey shim stubs instead of real `ffmpeg.exe` / `ffprobe.exe` binaries (`FastMojoApp-Windows-x64-Rust-Beta.zip` now ships full media probing & audio transcoding).
- **Direct Audio Track Dropdown (`DTS`, `Dolby Atmos / E-AC3`, `AC3`, `TrueHD`, `AAC`, `FLAC`, `OPUS`):** Removed confusing language preference selectors and replaced them with a direct **Audio Track** dropdown + stereo `-ac 2` browser decoding fallback and HTML5 `audioTracks` detection.
- **Zero-Upload Local File Pickers:** Wired **Add to Local Library (0 Upload)** and **Pick Single File** directly to `/api/system/pick-files` and `/api/system/pick-file` with `<input type="file">` fallback.
- **Android Matroska/EBML Probe Fallback:** Added pure-Rust container header fallback parsing for `v_...` / `a_...` Android MediaStore FDs.
- **Boot Splash Version Tag:** Added live `v{APP_VERSION}` badge on desktop, web, and Android splash screens.

## [v3.2.4.52]

### Added & Fixed
- Added fast audio-only `.m4a` track extraction endpoints (`/api/media/audio-stream/{filename}`, `/api/media/local-audio-stream/{item_id}`) + companion `#theatre-alt-audio` player.
- Added dedicated **File Manager** page (`Files` route) and `1.90:1 IMAX` aspect ratio preview.
- Improved song album-art fetching & aborted-load handling in music player.

## [v3.2.4.51]

### Added
- Windows **Rust Core Beta** installer & portable archive (`core-rs` + `wry` WebView2 shell).
- **Movie Party** synchronized watch-party streaming (`5-min` QR / OTP + Projector Mode).
- Unified **Lost at Sea** 404 / offline fallback view.
