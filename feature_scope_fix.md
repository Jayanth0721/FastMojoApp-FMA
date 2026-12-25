# Convert Section — Feature Scope Audit & Fix Plan

**Status:** Step 1 (**Truth-in-advertising + effective `/api/convert/formats` + `xlsxwriter` guard**) and Step 2/3 reliability pass (**cancelled-job output cleanup, batch ZIP excludes only self / includes user `.zip` outputs, history hides batch zip, transient poll retries, timeout auto-cancel, cancel error toast**) applied 2026-12-25. Remaining: FE dynamic `/api/convert/formats` consumption, same-stem collision suffixing, batch target-pill freeze, Android `parity_convert.rs` expansion, `LOW-2`, `LOW-3`.
**Date:** 2026-12-25
**Scope:** Convert workspace (Format Converter, PDF Workbench entry points, Conversion History, presets/radial wheel), Python backend, and Android `core-rs` conversion parity.
**Method:** Source audit of `frontend/src/pages/convert.rs`, `backend/routers/convert.py`, `backend/services/converter.py`, `backend/services/jobs.py`, `android/core-rs/src/convert_docs_media.rs`, `android/core-rs/src/convert_data.rs`, `android/core-rs/tests/parity_convert.rs`, and README format/capability claims; direct Python conversion probes; Python test runs; matrix comparison.

---

## Verified Baseline

What is already in place and working:

- **Format matrices match between Python and Android Rust** for all 55 source extensions in `SUPPORTED_FORMATS` / `SUPPORTED_FORMATS_TABLE`.
- **Universal archive targets:** `get_supported_target_formats()` (Python) and `supported_targets_for()` (Rust) both append `zip` and `tar.gz` for every non-archive source.
  - Direct Python probes succeeded: `pic.png -> zip`, `notes.txt -> tar.gz`, `data.csv -> zip`, `data.json -> zip`, `movie.mp4 -> zip`.
- **Traversal guards exist** for upload names, converted download/delete, and archive extraction.
- **Rust async job queue mirrors Python** in structure (2 concurrent jobs + pending cap, bounded queue, cancellation flags, timeout/staging temp files inside `config_home`).
- **Tests run during audit:**
  - `tests.test_app.FastMojoAppTests` convert/archive/structured-data/subtitle/async-job tests — **5 passed**.
  - `cargo test --manifest-path frontend/Cargo.toml path_display` — **4 passed**.
  - Release web UI build (`dx build --web --release`) — **succeeded**.
- **Not runnable in this environment:** Android Gradle/SDK/device build and `android/core-rs/tests/parity_convert.rs` (no Android SDK/NDK/Gradle wrapper present).

---

## Prioritized Findings

### HIGH-1 — Advertised formats include inputs/targets that fail or are not implemented

**Where:**
- `README.md` Supported Conversion Formats table (lines ~88–96) and converter feature summary (lines ~48–54).
- `frontend/src/pages/convert.rs` `get_available_targets` (~lines 208–261), `ACCEPTED_INPUT_FORMATS` (~lines 301–309), chip filter (~line 729).
- `backend/services/converter.py` `SUPPORTED_FORMATS` (~lines 75–137), `convert_uploaded_document` (~lines 1372–1466), `extract_pptx_slides` (~line 709).
- `android/core-rs/src/convert_docs_media.rs` `SUPPORTED_FORMATS_TABLE` (~lines 58–137).

**Findings:**
1. **`.doc` is accepted by the frontend but rejected by both backends.**
   - FE offers `doc` in `ACCEPTED_INPUT_FORMATS` and `get_available_targets("x.doc")` returns `pdf, pptx, txt, md, zip, tar.gz`.
   - Python `SUPPORTED_FORMATS` and Rust `SUPPORTED_FORMATS_TABLE` have no `"doc"` key, so upload returns `Unsupported input format '.doc'`.
   - README Documents input row omits `DOC` entirely, matching backend reality rather than UI.
2. **Legacy binary `.ppt` is presented as convertible, but only OOXML `.pptx` parsing exists.**
   - `ppt` is listed in Python/Rust matrices and frontend targets, but Python `extract_pptx_slides` calls `python-pptx.Presentation` which expects a `.pptx` ZIP package; a binary `.ppt` probe returned `File is not a zip file`.
   - Rust `extract_pptx_slides` likewise opens the input with `ZipArchive`, so binary `.ppt` fails the same way (different error text).
   - README lists `PPT` under Documents input.
3. **`WMA` is advertised in README Audio inputs but is in none of the matrices.**
   - README Media (Audio) input column includes `WMA`.
   - Python dispatch has `wma` in the media extension tuple, but `SUPPORTED_FORMATS` and Rust table omit `wma`, so validation rejects it before dispatch. FE also rejects/does not list it.
4. **README document/Data & Sheets claims exceed the matrix.**
   - README: `PDF ↔ DOCX/PPTX/TXT/MD/HTML` and `DOCX/PPTX → PDF` with target list including `HTML`.
     - Actual: `pdf` targets are only `docx, pptx, txt` (+ universal `zip, tar.gz`); `pdf -> md` and `pdf -> html` are rejected.
     - `docx`/`pptx` targets lack `html`, and `text/md -> html` is the only HTML path besides `csv -> html`.
   - README Data & Sheets: `CSV, JSON -> XLSX, JSON, HTML Table, CSV, TXT`.
     - Actual Python CSV targets: `xlsx, json, jsonl, yaml, toml, xml, html, zip, tar.gz` — **no `txt`**. Direct probe `data.csv -> txt` rejected. FE CSV list also omits `txt`.
     - JSON/L/NDJSON/YAML/TOML/XML `-> txt` exists, **but writes pretty-printed JSON**, not readable plain text, in both Python (`converter.py:1206-1207`) and Rust (`convert_data.rs:1222-1227`). Labeling it TXT is misleading.
   - README archive list highlights `ZIP, TAR, TAR.GZ, TAR.BZ2, TAR.XZ` plus 7z/RAR; those align with matrix, but see HIGH-2 for runtime differences.
5. **Frontend media matrix offers self-targets absent from backend matrices.**
   - FE video list for `mp4/mkv/mov/avi/webm` includes all five video targets (e.g. `mp4 -> mp4`, `mkv -> mkv`).
   - Python/Rust rows omit the same-format target for each video/audio container, so selecting a self-target fails validation (`Cannot convert '.mp4' to '.mp4'`).
   - Direct matrix comparison showed this is the main content mismatch (aside from `doc`).

**Impact:** Users see format chips/pills/presets for conversions that fail only after upload and job start. README is not a reliable capability contract.

**Recommended fix (report only):**
- Pick one source of truth for the matrix and generate/sync FE list + README + backend.
- Either remove unsupported promises (`doc`, legacy binary `ppt` hint, `wma`, PDF→MD/HTML, CSV→TXT, misleading TXT output) **or** add real implementations (e.g. `.doc` via LibreOffice/Word or reject clearly; label PPTX-only; decide WMA support).
- Make frontend target lists identical to backend `get_supported_target_formats` (including universal `zip`/`tar.gz`).
- Unit-test every matrix cell end-to-end (or capability-tag expected unsupported pairs).

---

### HIGH-2 — Android Rust conversion parity is matrix-complete but fidelity/runtime-divergent and largely untested

**Where:**
- `android/core-rs/src/convert_docs_media.rs` (`extract_pdf_pages_text` line 599, `extract_pptx_slides` line 746, `render_note_pdf` usage lines 1295/1308/1402/1470, hand-written DOCX/PPTX XML writers).
- `android/core-rs/src/convert_data.rs` (`convert_structured_data` line 1207, archive caps lines 36–38, pure-Rust decoders, CLI fallback lines 1819–1890).
- `android/core-rs/tests/parity_convert.rs` (only one shared parity test; selected pairs).

**Findings:**
1. **Document generation is much simpler than Python desktop path.**
   - Rust writes DOCX/PPTX as minimal handcrafted OOXML (`write_docx_from_paragraphs`, `write_pptx_from_slides`) instead of `python-docx`/`python-pptx` objects; formatting, layouts, and reliability differ.
   - Rust emits PDFs for TXT/MD/EPUB/RTF/PPTX/DOCX via shared `render_note_pdf` plain-note renderer; Python uses ReportLab templates, python-pptx slide rendering, optional LibreOffice/Word/COM, and dedicated structured layouts.
   - Rust PDF text extraction is custom/stream-based; Python uses `PyPDF2`. Rust PPTX/DOCX extraction is custom XML traversal; Python uses `python-pptx`/`python-docx`.
   - Image conversion uses Rust `image` crate encoders/quality/scale; Python uses Pillow + Lanczos. Byte-level/fidelity parity is not covered.
2. **Archive runtime safety limits differ.**
   - Rust enforces hard limits: `MAX_ARCHIVE_ENTRIES = 2_000`, `MAX_ARCHIVE_ENTRY_BYTES = 64 MiB`, `MAX_ARCHIVE_TOTAL_BYTES = 100 MiB`, plus bounded CLI timeout (`CLI_ARCHIVE_TIMEOUT`).
   - Python has path traversal checks but no equivalent total-entry/decompressed-size caps; `7z`/`rar` uses host `7z`/`tar.exe` with its own timeout.
   - This is good for Android safety but must be documented as an intentional divergence; large archives that work on desktop Python may fail on Android Rust.
3. **Parity test coverage is narrow.**
   - `parity_convert.rs` checks matrix presence, unsupported extension, image round-trip, a few docs (`txt->pptx`, `txt->pdf`, `csv->xlsx`, `rtf->txt`), list/delete/batch ZIP, traversal, structured JSON round-trip, subtitles, and a few archive transitions.
   - It does not cover legacy/edge formats, PDF/DOCX/PPTX extraction fidelity, optional dependency failure paths, cancellation mid-job, or stress limits.
   - Android runtime build/tests could not be executed here (no Android SDK/NDK/Gradle wrapper), so JSON parity is source-verified only.

**Impact:** Same UI format wheel can produce different content/fidelity on desktop vs Android, and large/optional-feature jobs may fail on Android only.

**Recommended fix (report only):**
- Define an explicit platform capability contract: either gate unsupported/fidelity-sensitive conversions in UI on Android, or invest in native Rust parity for docs (PDF/DOCX/PPTX/image).
- Document Android size/count limits and optional CLI requirements (`ffmpeg`, `7z`/`rar`).
- Expand `parity_convert.rs` (fixture-based structural checks for PDF/DOCX/PPTX/XLSX/HTML, archive limit tests, cancellation tests) and run it in CI with Android/Rust toolchain.

---

### MEDIUM-1 — Capability reporting, API format list, and frontend target list are out of sync; optional dependencies are not gated in UI

**Where:**
- `backend/routers/convert.py:41-43` (`/api/convert/formats` returns raw `SUPPORTED_FORMATS`).
- `android/core-rs/src/convert_docs_media.rs:273` (`supported_formats_json` returns raw table).
- `backend/services/converter.py:523-540` (`convert_csv_to_xlsx` uses `xlsxwriter.Workbook` without checking `XLSX_AVAILABLE`); optional deps `DOCX_AVAILABLE`, `REPORTLAB_AVAILABLE`, `MARKDOWN_AVAILABLE`, `PPTX_AVAILABLE`, `has_ffmpeg()`, LibreOffice/Word.
- `frontend/src/pages/convert.rs:549` uses `caps` only for four header badges; queue/presets never disable unsupported targets; `get_available_targets` hardcodes matrix.

**Findings:**
1. **`/api/convert/formats` under-reports real accepted targets.** It returns the raw table without the universal `zip` / `tar.gz` additions that validation accepts (both Python and Rust). Any future dynamic consumer that trusts this endpoint will omit those targets.
2. **Frontend does not consume `/api/convert/formats` at all.** It hardcodes its own matrix and default targets, so API/matrix changes cannot reach UI automatically (source of HIGH-1 drift).
3. **Optional dependency failures surface as job errors, not disabled actions.**
   - If `xlsxwriter` is missing (`XLSX_AVAILABLE = False`), `convert_csv_to_xlsx` still tries `xlsxwriter.Workbook`, producing an ImportError/attribute error; capability health reports `spreadsheets: false` but CSV→XLSX remains selectable in UI.
   - Same pattern for missing `python-docx`/`PyPDF2`/`reportlab`/`python-pptx`/`ffmpeg`/LibreOffice: job starts, then fails with a backend error string.
   - Rust on Android does not have these Python optional deps but has its own runtime dependency (FFmpeg CLI/lib, 7z) and no matching capability probe in `/api/convert/formats`.
4. **Presets only apply to already-queued compatible items.** `PRESETS` click handler sets queue target only when `avail.contains(target)` and otherwise silently counts 0 while toasting that next compatible files will convert (`convert.rs:848-857`). There is no backend validation, and a preset whose title implies a source (e.g. “PDF → Word”) can leave incompatible queued files unchanged without clearly listing which items were skipped.
5. **No `/api/capabilities` per-format/target flag.** `/api/health` capabilities are coarse booleans (`pdf_to_docx`, `docx_to_pdf`, `images`, `text_to_pdf`, `spreadsheets`, `ffmpeg`, ...) and do not map each format/target pair to runtime availability.

**Impact:** Users can queue conversions that are guaranteed to fail on a stripped/portable/Linux install. Format list consumers can lose `zip`/`tar.gz` support. Growth is fragile because three matrices must be edited by hand.

**Recommended fix (report only):**
- Make `/api/convert/formats` return effective targets (`get_supported_target_formats` semantics, including universal archive targets) and optionally include per-target required backend/capability metadata.
- Feed FE matrix from this response (with fallback to a shared generated constant) and disable/label targets when required capability is missing.
- Guard every optional-dependency branch with its flag and return a clean actionable error; disable corresponding UI pills.
- Make preset application show “Applied X to N, skipped M incompatible” or only enable when matching items exist.

---

### MEDIUM-2 — Batch ZIP and output naming semantics do not match what the UI implies

**Where:**
- `backend/routers/convert.py:51-59` (`GET /api/convert/batch-zip` calls `create_batch_zip()` with no selection).
- `backend/services/converter.py:1495-1515` (`create_batch_zip` scans all of `CONVERT_DIR`, skips `.zip` and hidden files).
- `android/core-rs/src/convert_data.rs:2048` (`create_batch_zip` scans converted dir, skips hidden/zip/tmp).
- `backend/services/converter.py:1393` output `out_filename = f"{stem}.{target}"`; Rust `convert_docs_media.rs` formats same `stem.target`.
- `frontend/src/pages/convert.rs` “Download All (ZIP)” (~line 1255) and history ZIP button (~line 1306) both hit the same endpoint.

**Findings:**
1. **“Download All” downloads everything in `converted/`, not the current queue or a chosen set.**
   - `create_batch_zip()` ignores filename list by default and zips every non-hidden file in `CONVERT_DIR`.
   - Because history lists every file in `CONVERT_DIR`, the history download happens to cover history, but the queue button also includes old outputs from prior sessions/other tools.
   - The generated `FastMojo_Batch_Converted.zip` lives inside `CONVERT_DIR`; it is excluded from its own archive only because `.zip` files are skipped. That also means **ZIP conversion outputs / split ZIP outputs are never included** in batch ZIP.
2. **Same-stem conversions overwrite prior outputs silently.**
   - Both Python and Rust name outputs `stem.target` in `converted/`. Converting `report.pdf -> docx` and `report.pdf -> txt` creates `report.docx` and `report.txt`, but converting another `report.pdf` or `report.docx -> docx` overwrites existing `report.docx`. No collision suffix or warning is applied.
3. **History/list ordering and inclusion** are by directory scan mtime; hidden files skipped, generated batch zip shown in history list too (`list_converted_files` does not skip `.zip`), so users may see `FastMojo_Batch_Converted.zip` and can download/delete it.

**Impact:** Users may believe the ZIP contains only their queue; stale outputs are bundled. Converted ZIP artifacts can’t be batch-downloaded. Outputs can be silently replaced, breaking earlier history/download links pointing to the filename.

**Recommended fix (report only):**
- Support explicit filename list/queue selection on `/api/convert/batch-zip` (POST body or query param), or label the existing action “ZIP all converted files”.
- Either include non-temporary converted `.zip` outputs in batch ZIP (with a separate staging path outside `CONVERT_DIR`) or document exclusion and exclude generated batch ZIP from history listing.
- Add collision policy: unique suffix (`name (2).docx`) or clear overwrite confirmation, mirrored in Rust; return actual output filename from job result.

---

### MEDIUM-3 — Cancellation, timeout, polling, and batch controls have reliability gaps

**Where:**
- `backend/services/jobs.py:26-79` (`_run_convert_worker` only checks cancelled before start and before status update), `cancel_job` line 123 marks status only.
- `frontend/src/pages/convert.rs:423-424` (720 × 250 ms poll), `~460` timeout marks local error, `~1001` cancel ignores API result, `~1183` batch loop clones queue snapshot.
- `android/core-rs/src/convert_docs_media.rs:1731-1835` (Rust checks cancel flag before/after conversion and before copying output).

**Findings:**
1. **Python cancellation does not stop the worker or prevent output creation.**
   - `cancel_job` sets job status to `cancelled`, but `_run_convert_worker` is already inside `convert_uploaded_document` (e.g. long FFmpeg/LibreOffice/archive job). There is no cancel check inside converter, so the worker continues, writes the file into `converted/`, then returns; `_run_convert_worker` skips final status update because job is cancelled. A “cancelled” job can still produce an output file and side effects.
   - Rust is better: `convert_document_sync` checks `cancel_flag` before and after synchronous conversion before rename/copy, so cancelled jobs are less likely to persist output, though mid-conversion subprocesses are not killed. No parity test covers this.
2. **Frontend timeout does not cancel backend job.**
   - After 720 polls × 250 ms (~180 s) the item is marked `Conversion timed out` locally without calling `/cancel`; backend thread may still complete and write output that appears later in history. Poll interval is implemented via `document::eval("new Promise(setTimeout...)")`, adding overhead and depending on eval availability.
3. **Transient poll errors immediately fail the queue item.**
   - Any `Ok(st)` with `st.success == false` or `Err` sets item Error and returns; there is no retry/backoff. A brief network/local-server interruption permanently marks a running conversion failed in UI even if backend completes.
4. **Cancel button ignores API failures** (`let _ = api.convert_cancel_job(...)`) and gives no toast; status changes only when the next poll observes `cancelled`. If cancel request fails, UI silently keeps polling.
5. **Batch conversion uses a cloned snapshot and does not freeze target controls.**
   - `Convert All` clones queue items at click time and runs sequentially; only Clear/Remove/Convert buttons are disabled during batch (`is_batch_converting`), while target pills and radial wheel slices remain clickable. Changes made while batch is running won’t affect the in-flight snapshot, causing UI/state confusion.
   - `Clear`/`Remove` disabled but `Download`/history actions remain active; `Success` items are skipped in batch.
6. **Rust queue has pending/active cap behavior not mirrored in UI** (Rust rejects when `active_count >= MAX_CONCURRENT_JOBS + MAX_PENDING_JOBS`); Python uses unbounded `_JOBS` up to pruning cap 120 with only 2 executor workers and no queue-length rejection. Batch of many files on Android can hit queue limit errors mid-batch.

**Impact:** Cancelled/timeout jobs can still write files; transient errors cause false failures; batch state can diverge.

**Recommended fix (report only):**
- Pass a cancellation token/flag into Python converter and check before heavy steps/output copy; kill subprocess on cancel if possible.
- On FE timeout, call cancel endpoint, retry transient poll errors with backoff, show cancel API error toast, and update item to canceling.
- Disable target pills/wheel (and preset/clear options) during batch, or make batch read live queue state per item deliberately.
- Align queue admission policy between Python and Rust and surface a clear “queue full” error.

---

### LOW-1 — Frontend target-matrix edge cases (radial wheel truncation, archive aliases, hidden chips, self-targets)

**Where:** `frontend/src/pages/convert.rs` `get_available_targets` (~208–261), `extract_ext_compound` (~198), `ACCEPTED_INPUT_FORMATS` (~301), chip filter (~729), radial `take(14)` (~1456).

**Findings:**
1. **Radial wheel truncates after 14 targets.** `targets.into_iter().take(14)` drops the last targets for 16-target media files (`mp4/mkv/mov/avi/webm`): the universal `zip` and `tar.gz` options are missing from the wheel, though queue target pills render all targets.
2. **Archive alias target lists differ from backend.**
   - FE: `tgz` -> `zip, tar, tar.bz2, tar.xz` (omits `tar.gz` self target); `tbz2` omits `tar.bz2`; `txz` omits `tar.xz`.
   - Python matrix for aliases: `tgz` -> `zip, tar, tar.gz, tar.bz2, tar.xz`; `tbz2` -> `zip, tar, tar.gz, tar.bz2, tar.xz`; `txz` -> `zip, tar, tar.gz, tar.bz2, tar.xz`.
   - FE also maps `tar.gz` and `tgz` to same general list which lacks `tar.gz` for canonical tar.gz. (Python canonical `tar.gz` omits `tar.gz` too; only aliases include self target; parity check flagged alias differences.)
3. **Hidden chips still accepted by input/drop.** `chip_labels` filters out `doc`, `ppt`, `jpeg`, but `accept_attr` includes `.doc` and `.ppt`, so file picker/drop accepts them and enqueues with offerings (`.doc` is invalid backend). `jpeg` is valid backend but hidden from chips (probably intentional as JPG synonym).
4. **Media self-targets** as noted in HIGH-1 (FE lists `mp4` as target for `mp4`, etc.) are offered in both queue pills and wheel and fail backend validation.

**Recommended fix (report only):** Remove truncation or paginate wheel; generate FE target lists from backend matrix; unhide valid `jpeg` or explain aliases; remove invalid self-targets.

---

### LOW-2 — Global conversion options and presets are sent/applied imprecisely

**Where:** `frontend/src/pages/convert.rs` quality/scale/bitrate signals (~521–523), `execute_convert_job` (~384–386), presets strip and `PRESETS` handler (~695–705, ~848–857); backend `convert_file`/`create_convert_job` accept all params but only image uses quality/scale, media uses bitrate.

**Findings:**
- FE always sends `Some(quality)`, `Some(scale)`, `Some(bitrate)` for every job, even documents/archives/subtitles where backend ignores them. Rust ignores unused params too, but contract is implicit and untested.
- Quality slider help says applies to WebP/JPEG; for PDF/image conversion quality/scale effects depend on branch (e.g. GIF/APNG/PDF image encoder behavior). Some options have no effect on listed targets without disabling/labeling.
- Presets do not validate source/target compatibility beyond `get_available_targets`; a preset can report “Next compatible files will convert to …” while queue has incompatible files, with no indication which files will be skipped. Preferred target strip similarly only affects future files whose default supports it.
- There is no per-target preset mapping (e.g. document→PDF vs image→JPG target conflicts); global single `preferred_target` can be confusing when multiple file categories are queued.

**Recommended fix (report only):** Only send relevant params (or document API ignores them); annotate irrelevant controls; show explicit applied/skipped counts or filter presets by current queue.

---

### LOW-3 — Latent placeholder fallbacks and untested unreachable branches

**Where:** `backend/services/converter.py:858-860` (`convert_any_to_pptx` else “Imported Document” placeholder), `android/core-rs/src/convert_docs_media.rs:1470-1480` (`(_, "pptx")` writes placeholder PPTX).

**Findings:**
- Both backends contain a generic “Imported Document” placeholder fallback for any unmatched source targeting `pptx`. Under the current matrix all valid `pptx`-target sources (`pdf`, `docx`, `txt`, `md`) are handled explicitly, so this branch is effectively unreachable through `/api/convert` today.
- However, `pptx`/`ppt` source handling in Python dispatches `else` silently for unexpected targets if matrix and dispatcher diverge (e.g. `src_ext in ("pptx","ppt")` block has no final else; falls through to `elif target == "pptx"` false and later no branch? Actually after `elif src_ext in ("pptx","ppt")` there is no `src_ext` else if target unsupported within block, then later image/doc branches skipped, ends in `else: raise Unhandled conversion pair`; so not silent). Still, future matrix expansion (e.g. adding `docx -> pptx` variants) can hit placeholders instead of real conversion.
- No tests assert placeholder branches are unreachable.

**Recommended fix (report only):** Replace placeholder fallbacks with explicit errors or real extractors, and add a matrix coverage test proving every valid source/target pair dispatches to a real converter.

---

## Suggested Order of Fixes

1. **Truth-in-advertising pass (HIGH-1 + LOW-1):** reconcile README, FE target lists, and backend matrices; remove/gate `doc`, binary `ppt`, `wma`, invalid doc targets, CSV→TXT, media self-targets; make `/api/convert/formats` report effective targets.
2. **Capability gating + shared matrix (MEDIUM-1):** expose effective per-format capability; guard optional deps; drive FE from API/constant; fix xlsxwriter check.
3. **Job lifecycle reliability (MEDIUM-3):** Python cancel token, FE timeout cancel, transient retry, batch control freeze, queue limit parity.
4. **Batch ZIP / naming semantics (MEDIUM-2):** selection-scoped ZIP or accurate labeling, include/handle ZIP outputs, collision policy.
5. **Android parity hardening (HIGH-2):** expand parity tests and document/centralize divergence; decide whether to gate fidelity-sensitive conversions on Android.
6. **Polish (LOW-2 + LOW-3):** option relevance, preset feedback, remove latent placeholder fallbacks.

---

## Verification Notes

- Direct Python probes confirmed:
  - `note.doc -> pdf/txt` fails unsupported.
  - Binary `.ppt`-style bytes `deck.ppt -> pdf` fails `File is not a zip file` (python-pptx path).
  - `song.wma -> mp3` fails unsupported.
  - `data.csv -> txt` rejected; `data.json -> txt` succeeds (content is pretty-printed JSON).
  - `pic.png -> zip`, `notes.txt -> tar.gz`, `data.csv -> zip`, `data.json -> zip`, `movie.mp4 -> zip` succeed.
- Python convert tests passed (5): `test_convert_validation_and_traversal_guard`, `test_archive_conversion`, `test_structured_data_cross_conversion`, `test_subtitle_and_ebook_conversion`, `test_async_convert_job_and_media_trim_validation`.
- Rust `path_display` tests passed (4); Android Rust workspace tests remain unrun due to missing Android tooling.
- Temporary outputs created by audit probes under `converted/` were removed; only pre-existing workspace changes remain.
