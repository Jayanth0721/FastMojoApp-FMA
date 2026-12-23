# FastMojoApp File Manager Implementation Plan

> Reference: [Koimsurai/Arke](https://github.com/Koimsurai/Arke) (`AGPL-3.0`, Rust + GPUI Windows File Explorer)
> Target: FastMojoApp (`Dioxus 0.7` WASM UI · `core-rs` Rust backend · `FastAPI` Python desktop backend · `Android` native shell)

---

## 1. Design Principles (Borrowed from Arke)

1. **Never block the UI:** Directory listing, sorting, thumbnails, search, and file operations all run off the UI thread. A slow folder, 100,000+ entries, or an offline network share must never freeze scrolling, typing, or tab switching.
2. **Fast bulk file ops:** Copy several files concurrently, send whole folders to the Recycle Bin in one OS call, and track each job with pause/resume/cancel + undo/redo.
3. **Instant search:** Maintain a lightweight local filename index for fast search-as-you-type across configured roots and local drives.
4. **Built for power browsing:** Tabs, saved workspaces, per-folder view memory, and dual-pane split view with content comparison.
5. **Safe & reversible:** Never require administrator rights at launch, never modify OS defaults unless the user opts in, keep all remote/LAN access behind FastMojoApp's LAN privacy lock, and keep SHA-256 verification on releases.

> Note: Arke renders natively with GPUI. FastMojoApp keeps its cross-platform **Dioxus 0.7 + WebView2/WebView** UI while adopting Arke's module boundaries, async job model, UX flows, and performance targets.

---

## 2. Current State vs. Target

| Area | Current FastMojoApp ([files.rs](frontend/src/pages/files.rs)) | Target File Manager |
| :--- | :--- | :--- |
| Scope | Shows workspace buckets (`Vault`, `Media`, `Converted`) | Full local drive & folder browser + workspace shortcuts + archives + remote shares |
| Listing | Single flat table fetch | Async paginated/virtualized listing (`Details`, `List`, `Icons`, `Columns`, `Photos`) |
| File ops | Download / open / handoff to Studio/Transfer | Copy, Move, Parallel Queue, Pause/Cancel, Recycle Bin, Undo/Redo, Batch Rename, Shelf |
| Preview | Opens player/editor page | Instant `Space` **Quick Look** overlay (images, PDF, Markdown, code, audio, video, archives) |
| Search | Client-side filter on loaded rows | Incremental local index + filters (`type:`, `size:`, `modified:`, content search) |
| Navigation | Single tab | Vertical/horizontal tabs, breadcrumbs, Back/Forward history, Dual-Pane Split View |

---

## 3. Module-Wise Plan

### Module 1 — Filesystem Core & Async Directory Engine
**Files to create/update:**
- Rust: `android/core-rs/src/fs_manager.rs` (wired in `android/core-rs/src/server.rs`)
- Python: `backend/services/fs_manager.py`, `backend/routers/fs_manager.py` (wired in `app.py`)
- Shared types/client: `frontend/src/api/types.rs`, `frontend/src/api/client.rs`

**Responsibilities:**
- Enumerate system drives / mount points (Windows `C:\`, `D:\`, etc.; Android internal/SD roots via `LocalMediaBridge`).
- List directory contents off the main thread with streaming/batched responses and cancellation tokens.
- Fail fast with short timeouts on unreachable network shares (report offline status cleanly without stalling browsing).
- Return entry metadata: `id`/`path_token`, `name`, `is_dir`, `size`, `modified_ms`, `created_ms`, `ext`, `mime`, `hidden`, `readonly`, `child_count_hint`.
- Enforce path safety (reject invalid traversal/null bytes, restrict remote LAN clients to allowed roots unless `lan_full_access` is enabled).

**API Endpoints:**
- `GET /api/fs/roots` — drives, user folders (`Desktop`, `Documents`, `Downloads`, `Videos`, `Music`, `Pictures`), FastMojoApp workspaces (`Vault`, `Uploads`, `Converted`), and configured NAS shares.
- `GET /api/fs/list?path=...&sort=name&order=asc&show_hidden=false&cursor=...&limit=500` — fast paginated directory listing.
- `GET /api/fs/stat?path=...` — single item details & folder size calculation (async/background).
- `POST /api/fs/mkdir` — create folder.
- `POST /api/fs/rename` — single rename with collision check.

---

### Module 2 — Background File Operations, Job Queue & Undo/Redo
**Files to create/update:**
- Rust: `android/core-rs/src/fs_jobs.rs`
- Python: `backend/services/fs_jobs.py`
- UI component: `frontend/src/components/fs_jobs_drawer.rs`

**Responsibilities:**
- **Parallel Copy / Move:** Worker pool copies multiple small files simultaneously; buffers large files cleanly with live bytes/sec & ETA.
- **One-Step Recycle Bin Delete:** Use OS native Recycle Bin API (`SHFileOperationW` / `IFileOperation` on Windows; Trash API on Linux/Android fallback) so deleting a folder of 20,000 files finishes in one step instead of deleting file by file. Permanent delete (`Shift+Delete`) asks for confirmation.
- **Job Queue Controls:** Pause, resume, cancel individual jobs; conflict dialog (`Replace`, `Skip`, `Keep Both`, `Apply to all`).
- **Undo / Redo Journal:** Record reversible ops (`rename`, `move`, `copy`, `mkdir`, `trash`) in an in-memory/SQLite ring buffer.
- **Batch Rename:** Pattern templates (`{name}`, `{n:03}`, `{date}`, `{ext}`), find/replace, regex, case transform, with live before/after preview before committing.
- **File Shelf (Staging Tray):** Collect files from multiple folders into a temporary tray, then drag/move/copy/convert/share/ZIP the entire batch in one action.

**API Endpoints:**
- `POST /api/fs/jobs/copy` · `POST /api/fs/jobs/move` · `POST /api/fs/jobs/delete` (`trash: bool`)
- `GET /api/fs/jobs` — active & recent jobs with live progress (or SSE events on `/api/events`).
- `POST /api/fs/jobs/{job_id}/pause` · `/resume` · `/cancel`
- `POST /api/fs/undo` · `POST /api/fs/redo`
- `POST /api/fs/batch-rename` (`dry_run: bool`)

---

### Module 3 — Instant Search & Local Filename Indexer
*Inspired by Arke's `crates/indexd`.*

**Files to create/update:**
- Rust: `android/core-rs/src/fs_index.rs`
- Python: `backend/services/fs_index.py`
- UI: search bar & filter chips inside `frontend/src/pages/files.rs`

**Responsibilities:**
- Opt-in background indexer for local roots/drives (persisted compact index in SQLite/binary cache, zero admin rights required).
- Incremental watcher refresh (debounce file create/rename/delete events).
- Search-as-you-type with structured filters:
  - Extension/type: `type:video`, `type:pdf`, `ext:mkv`
  - Size: `size:>100mb`, `size:<1mb`
  - Modified date: `modified:today`, `modified:>2026-01-01`
  - Optional content search inside text/Markdown/code files (bounded thread pool + cancel on new keystroke).
- Fallback live directory scan when a folder is outside indexed roots.

**API Endpoints:**
- `GET /api/fs/search?q=...&root=...&limit=200`
- `GET /api/fs/index/status` · `POST /api/fs/index/rebuild` · `POST /api/fs/index/config`

---

### Module 4 — Multi-View UI, Virtualization & Per-Folder State
*Inspired by Arke's `crates/ui`.*

**Files to update:**
- `frontend/src/pages/files.rs`
- `frontend/assets/app.css`
- Optional helper: `frontend/src/components/fs_views.rs`

**View Modes:**
1. **Details:** Virtualized sortable columns (`Name`, `Modified`, `Type`, `Size`) with resizable column widths.
2. **List:** Compact multi-column scannable list.
3. **Icons / Grid:** Lazy-loaded async thumbnails (images + video frame posters via existing FFmpeg/Image pipelines, cached on disk).
4. **Columns (Miller View):** Side-by-side parent → current → preview columns for rapid tree diving.
5. **Photos Timeline View:** Uncropped aspect-ratio-preserving photo grid grouped by **Year / Month** headers with jump scrubber on the side.

**Per-Folder View Memory:**
- Persist `{ view_mode, sort_by, sort_order, group_by, columns, show_hidden }` per normalized folder path in `localStorage` / SQLite settings.

**Performance Requirement:**
- Windowed/virtualized DOM rendering so folders with 10,000–100,000 entries keep scrolling smooth at 60 FPS inside WebView2/Android WebView.

---

### Module 5 — Tabs, Workspaces & Dual-Pane Split View
**Files to create/update:**
- `frontend/src/pages/files.rs`
- `frontend/src/components/fs_pane.rs`

**Responsibilities:**
- **Tabs:** Multi-tab browsing (vertical sidebar tab list or compact top tab strip) with pinned tabs and middle-click close.
- **Workspaces:** Save/restore named sets of open tabs (e.g., `Media Editing`, `Study PDFs`, `Downloads Cleanup`).
- **Dual-Pane Split View:** Two independent panes inside one tab:
  - Toggle **Sync Navigation** (matching relative subfolders scroll/navigate together).
  - **Compare Folders** highlight (`only in left`, `only in right`, `newer`, `size differs`).
  - One-click **Copy to Other Pane** / **Move to Other Pane**.

---

### Module 6 — Quick Look Preview & Formats Integration
*Inspired by Arke's `crates/formats`, `crates/video`, `crates/notes` — reuses FastMojoApp's existing engines.*

**Files to create/update:**
- `frontend/src/components/fs_quick_look.rs`
- Reuse: Theatre Player (`media.rs`), PDFium Workbench (`pdf_workbench.rs`), Markdown Vault preview (`vault.rs`), Converter (`convert.rs`)

**Supported `Space` Key Previews:**
- **Images & Camera Raw:** Fit/zoom preview + dimensions/EXIF basics.
- **PDF:** First/multi-page preview via existing PDFium endpoint.
- **Markdown / Text / Code:** Formatted `.md` or syntax-styled text preview (truncated safely for huge files).
- **Video / Audio:** Lightweight inline preview player + button to open in full **Theatre Player** (with DTS/Atmos audio track dropdown & subtitles).
- **Archives (`ZIP`, `7Z`, `TAR`, `RAR`):** Listing of contents, entry counts, and uncompressed sizes.
- Arrow keys (`↑`/`↓`/`←`/`→`) step to previous/next item while Quick Look stays open.

---

### Module 7 — Context Menu, Keyboard Navigation & Accessibility
**Files to create/update:**
- `frontend/src/components/fs_context_menu.rs`
- `frontend/src/pages/files.rs`

**Responsibilities:**
- **Fast Context Menu:** Open, Open with FastMojoApp Player / PDF Workbench / Converter, Quick Look (`Space`), Add to Shelf, Copy/Cut/Paste, Copy Path, Rename (`F2`), Batch Rename, Send to Transfer (QR/PIN), Delete (`Del` → Recycle Bin, `Shift+Del` → Permanent), Properties.
- **OS Shell Fallback:** One-click **"Show in System Explorer / More OS Options"** on Windows (keeps FastMojoApp crash-isolated from buggy third-party shell extensions).
- **Configurable Shortcuts:** Arrow nav, `Enter` open, `Backspace`/`Alt+←` back, `Alt+→` forward, `Space` Quick Look, `F2` rename, `Ctrl+F` search, `Ctrl+L` address bar, `Ctrl+Shift+N` new folder, `Ctrl+Z`/`Ctrl+Y` undo/redo, `Ctrl+T` new tab, `Ctrl+W` close tab, `F3` toggle split view.
- **Accessibility:** Proper ARIA roles (`grid`, `row`, `treeitem`), keyboard focus ring, live region announcements for job completions & offline share errors.

---

### Module 8 — Remote Places & Virtual Archive Browsing
*Inspired by Arke's `crates/remote` & `crates/formats`.*

**Files to create/update:**
- Rust: `android/core-rs/src/fs_archives.rs`
- Python: `backend/services/fs_archives.py`
- Reuse: existing `cloud` configs (`CasaOS`, `TrueNAS`, `WebDAV`, `Google Drive`, `Dropbox`) and `transfer` (QR/PIN Wi-Fi file transfer).

**Responsibilities:**
- **Virtual Archive Folders:** Double-click `.zip`, `.tar.*`, `.7z`, `.rar` to browse inside like a normal folder; drag/extract selected entries or extract all in background job queue.
- **Network Shares / WebDAV / NAS:** Short connect timeout, offline indicator chip, concurrent small-file upload/download queue.
- **Experimental Phase:** Optional SFTP/FTP mount entries with clear local credential warning (never committed to config templates).

---

### Module 9 — Security, Integrity & System Integration
**Already in FastMojoApp (`v0.9.0`):**
- `SHA256SUMS.txt` + GitHub Build Provenance Attestation on every release.
- Conditional SignPath Foundation Authenticode CI step in `.github/workflows/release.yml`.
- Zero admin rights required at startup.
- LAN privacy lock (`desktop_lan_stream_guard`) protecting files from remote Wi-Fi clients by default.

**Optional Additions (from Arke):**
- Add VirusTotal CI scan workflow (`.github/workflows/virustotal.yml`) after releases.
- Explicit **"What FastMojoApp changes on your system"** section in docs if optional OS integration (like "Open with FastMojoApp") is added.
- Clean uninstall / reset option keeping user data intact unless explicitly requested.

---

### Module 10 — Phased Delivery Roadmap & Test Checklist

#### Phase A — Core Explorer MVP (High Value, Lowest Risk)
- [x] `GET /api/fs/roots`, `/api/fs/list`, `/api/fs/stat`, `/api/fs/mkdir`, `/api/fs/rename` (Python + `core-rs` parity)
- [x] Breadcrumbs, address bar (`Ctrl+L`), Back/Forward history, sidebar places (`Drives`, `User Folders`, `Workspaces`)
- [x] `Details`, `List`, and `Icons` views with virtualized rendering
- [x] Basic Copy / Move / Recycle Bin Delete + Undo/Redo
- [x] `Space` Quick Look integrating existing Media Player, PDF viewer, Image preview, and Markdown preview

#### Phase B — Productivity & Power Features
- [x] Background Job Queue drawer (parallel copy, pause/resume/cancel, conflict dialog)
- [x] Batch Rename (live preview + templates + regex)
- [x] File Shelf staging tray (collect → move/copy/convert/ZIP/transfer)
- [x] Multi-tab browsing + Dual-Pane Split View (sync navigation + folder compare)
- [x] Per-folder view/sort/column persistence

#### Phase C — Speed & Advanced Places
- [ ] Local filename indexer (`fs_index`) + structured search filters (`type:`, `size:`, `modified:`)
- [x] Photos Timeline view (uncropped masonry grouped by Year/Month with jump scrubber)
- [x] Columns (Miller) view
- [ ] Virtual Archive browsing (`ZIP`/`7Z`/`TAR`/`RAR`)
- [x] Disk-cached async thumbnails (images + video poster frames; Python + `core-rs` parity)
- [x] Offline-fast NAS/WebDAV integration

#### Test Checklist (Required per Phase)
- Path traversal & null-byte rejection tests (`backend` + `core-rs` parity tests).
- Remote LAN lock blocks `/api/fs/*` unless `lan_full_access` is enabled.
- Large folder benchmark (`10,000+` synthetic files): UI stays responsive while listing/sorting.
- Offline/missing path returns fast structured error (no hang).
- Copy/Move/Rename/Undo/Redo preserve file contents and reject invalid overwrite collisions.
- `cargo check` (workspace + `frontend`) and `.venv\Scripts\python.exe -m unittest discover -s tests -v` pass with zero failures.

---

## 4. Non-Goals
- Replacing Windows Explorer system-wide by default (always opt-in only).
- Rewriting FastMojoApp's UI from Dioxus 0.7 to GPUI.
- Loading third-party Explorer shell extension DLLs in-process.
- Requiring administrator privileges to browse local files or search.
