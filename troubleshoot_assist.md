# Troubleshoot Assist — FastMojoApp CI & Build Failures

Quick-reference playbook for agents working in this repo so we catch build failures **before** pushing and avoid burning CI cycles.

## Recent CI Snapshot (last 100 GitHub Actions runs)
- **Total analyzed:** 100 (`69` passed, **`30` failed**, `1` in progress)
- **By workflow:**
  - `Build & Publish Multi-Platform Release`: **17 failures**
  - `Build Android APK & AAB`: **13 failures**
  - `Sanity Checks (Version, CSS & Syntax)`: **0 failures**

---

## Common Failure Patterns & Fixes

### 1. Kotlin / Media3 `Unresolved reference 'RESIZE_MODE_*'` (`MainActivity.kt`)
- **Seen in:** `v0.9.72-nextsteps-complete` (`run 53152852500`, `:app:compileDebugKotlin`).
- **Symptom:** `Unresolved reference 'RESIZE_MODE_FIT' / 'RESIZE_MODE_ZOOM' / 'RESIZE_MODE_FIXED_WIDTH' / 'RESIZE_MODE_FIXED_HEIGHT'` on `PlayerView`.
- **Root cause:** In AndroidX Media3, `RESIZE_MODE_*` constants live on **`AspectRatioFrameLayout`**, not `PlayerView`.
- **Fix:**
  ```kotlin
  import androidx.media3.ui.AspectRatioFrameLayout
  // Use AspectRatioFrameLayout.RESIZE_MODE_FIT, etc.
  ```

### 2. Rust Split / Refactor Visibility & Import Errors (`E0425`, `E0255`, `E0433`)
- **Seen in:** `v0.9.46`, `v0.9.48`, `v0.9.62`, `v0.9.70`, `v0.9.71`.
- **Symptoms:**
  - `E0425: cannot find function/type in this scope` (e.g., `extract_local_stream_id`, `quick_share_upload_files`, `parse_json` vs `fs_parse_json`, missing `use dioxus::html::FileData;`).
  - `E0433: failed to resolve: use of undeclared type Route` — inside page modules use `crate::app::Route::...`.
  - `E0255: the name X is defined multiple times` — duplicate `pub use` after extracting helpers.
  - Stray `#[allow(dead_code)]` orphaned at EOF when moving functions out of a file.
- **Prevention:** Whenever moving code between files in `frontend/src/pages/` or `android/core-rs/src/`:
  1. Mark shared helpers `pub(super)` (not private) and import them in the caller.
  2. Grep for all moved symbols across the repo before pushing.
  3. Check both ends of the cut for orphaned attributes (`#[allow(...)]`, `#[cfg(...)]`).

### 3. Rust Ownership / Borrow Errors (`E0277`, `E0308`)
- **Seen in:** `v0.9.62`.
- **Symptoms:**
  - `.copied()` on non-`Copy` types (use `.cloned()`).
  - Passing `&String` / `String` where `&str` is expected (use `.as_str()`).
- **Prevention:** Verify method signatures on Dioxus `Signal` / `ApiClient` / `serde` structs before editing. Keep closures capturing `ApiClient` (non-`Copy`) minimal and mark `mut` if they call `&mut ToastState`.

### 4. CSS Bundle Glob / `test_spa_routes_and_api_404` (`404 != 200`)
- **Seen in:** `v0.9.69` (`run 53122408333`).
- **Symptom:** `AssertionError: 404 != 200` on `/assets/app.css` in `tests/test_app.py`.
- **Root cause:** `frontend/assets/app.css` was split into `frontend/assets/styles/{01-base,02-media,03-studio,04-files,05-overrides}.css`.
- **Fix:** Ensure `app.py` falls back `app*.css` -> `01-base*.css` -> `*.css`, and `.github/workflows/sanity-checks.yml` checks `styles/*.css`.

### 5. Windows Python `TemporaryDirectory` Cleanup (`WinError 32`)
- **Seen in:** `v0.9.69` (`tests/test_security.py`).
- **Symptom:** SQLite file handle still open when `TemporaryDirectory` exits on Windows CI runner.
- **Fix:** Use `tempfile.TemporaryDirectory(ignore_cleanup_errors=True)`.

### 6. Dangling Route / Module / Test References After Removing a Feature
- **Seen in:** Removing `Performance` (`v0.9.72`/`v0.9.73`).
- **Checklist when deleting any feature:**
  1. `app.py` (router import + `include_router`)
  2. `android/core-rs/src/lib.rs` (`pub mod`) + `server.rs` (routes)
  3. `.github/workflows/build-android.yml` & `.github/workflows/release.yml` (dedicated `cargo test --test ...` lines)
  4. `frontend/src/app.rs` (`Route` enum + imports), `pages/mod.rs`, `components/shell.rs` (sidebar + Command Palette)
  5. `frontend/src/api/client.rs` & `types.rs`
  6. Run a full source-dir `Select-String` scan and confirm **0 hits**.

### 7. WinGet Manifest Schema Rejected
- **Seen in:** `microsoft/winget-pkgs#509398`.
- **Symptom:** Manifest schema `1.6.0` rejected (minimum `1.12.0`).
- **Fix:** Always use **`1.28.0`** schema URLs and `ManifestVersion: 1.28.0` in all 3 manifest files (`installer`, `locale`, `version`).

### 8. Windows Sandbox & `rtk` Quirks
- `git` and `gh` require `BypassSandbox: true` on Windows.
- `rtk` hook may alter `git checkout` — use `rtk bypass git checkout -- <file>` and confirm with `git diff --stat`.
- Never stage/commit `ROADMAP.md` (gitignored personal notes) or untracked scratch files (`Noticed to fixed.md`, `image*.png`, `media player.png`, `vault/2026/`, `converted/*`, `.agents/`, `openspec/`, `learning.md`).

### 9. Rust Raw String `r#"..."#` Terminated Early by JS `#hex` Color
- **Seen in:** `v0.9.73` (`run 53156829939`, `src/pages/compress.rs:202`).
- **Symptom:** `unknown prefix` errors right after a JS line containing `"#ffffff"` inside `r#"..."#`.
- **Fix:** Use `r##"..."##` whenever a raw string embeds CSS/canvas `#hex` colors.
- Also: use public `api.convert_download_url(&filename)` instead of private `api.url(...)` (`E0624`).

### 10. Local `let` Constants Left Behind When Extracting RSX Modal Slices (`E0425`)
- **Seen in:** `v0.9.78` (`run 53249003240`, `src/pages/files_modals.rs`).
- **Symptom:** `cannot find value 'chip_name' / 'chip_n' / 'chip_n3' / 'chip_date' / 'chip_ext' / 'pattern_hint' in this scope` (plus `unused_variables` warnings in `files.rs`).
- **Fix:** When extracting an RSX block into a new `#[component]`, check **lowercase** local bindings too (not just `Callback` / `Signal` / uppercase types) and move them into the new component.

### 11. Dioxus `use_route::<Route>()` Is a Value, Not a Signal (`E0618`)
- **Seen in:** `v0.9.78-back-stack` (`run 53250088591`, `src/components/shell.rs:53`).
- **Symptom:** `error[E0618]: expected function, found 'Route'` on `current_route()`.
- **Fix:** Use `use_effect(use_reactive(&current_route, move |route| { ... }))` instead of calling `current_route()`.

### 12. Office Preview Shape Classifier Tests (`'text'` vs `'rect'`)
- **Seen in:** `v0.9.77-office-arrows` (`run 53248710529`, `tests/test_office_preview.py:200`).
- **Symptom:** `AssertionError: 'text' not found in {'rect': ...}` after adding PPTX arrow/shape classification.
- **Fix:** When a PPTX `roundRect` / geometric shape carries text runs, assert against `by_kind.get("text") or by_kind.get("rect")` (or update the test to match the intentional shape `kind`).

### 13. PyMuPDF `doc.tobytes()` Has No `image_quality=` Argument
- **Seen in:** `v0.9.80-pdf-compress-presets` (`run 53259524762`) & `v0.9.81-opus-audio` (`run 53260034845`) — broke `test_pdf_cli.py` and `test_pdf_studio.py`.
- **Symptom:** `TypeError: Document.write() got an unexpected keyword argument 'image_quality'`.
- **Fix:** Call `doc.rewrite_images(dpi_target=dpi, quality=q)` before `doc.tobytes(garbage=4, deflate=True, clean=True)` (guard with `hasattr(doc, "rewrite_images")`).

### 14. JS `//` Comment Inside Rust `\`-Continued String Literal
- **Seen in:** `v0.9.90` (`frontend/src/app.rs:361`, `__fma_get_back_target`).
- **Symptom:** Rust strips the newline & whitespace after `\`, so `// ...` comments out the rest of the entire JS snippet → hard `SyntaxError: Unexpected end of input` on every app launch in Android WebView.
- **Fix:** Never use `//` comments inside `\`-continued Rust strings (remove them or use `/* ... */` / raw `r#"..."#`).

### 15. Bare `format!(...)` Inside Dioxus `rsx!` `if`/`else` Branch
- **Seen in:** `v0.9.92` (`run 53308289870`, `src/pages/media_player.rs:2018`).
- **Symptom:** `dx build` parse/compile error on `if cond { format!("{:.1} FPS", val) } else { "-- FPS" }`.
- **Fix:** Use Dioxus text interpolation directly (`"{val:.1} FPS"`) instead of bare `format!(...)` inside `rsx!`.

### 16. Use-After-Move & Uncommitted Struct Field (`E0382`, `E0609`)
- **Seen in:** `v0.9.92` (`run 53308289870`, `pdf_workbench.rs:720` & `settings.rs:64`).
- **Symptoms:**
  - `E0382: use of moved value: 'info'` after passing `info` by value into `hydrate_from_inspect(info, ...)`.
  - `E0609: no field 'show_fps' on type 'types::AppSettings'` when `types.rs` edit was left unstaged.
- **Fix:** Read scalar fields (`let page_total = info.page_count;`) **before** moving the struct, and always check `git status -s` for related unstaged schema files (`types.rs`, `storage_db.py`) before tagging.

### 17. Monolith Extraction Pitfalls (Dangling EOF `///`, Private `static`, Missing/Over-Trimmed Imports)
- **Seen in:**
  - `v0.9.97` (`run 53318814745` / `53318815055`, `vault_types.rs:219`)
  - `v0.9.98` (`run 53319921723` / `53319921859`, `convert_data.rs:1949`)
  - `v0.9.99` (`run 53321196505`, `pdf_edit_redact.rs:211`)
- **Symptoms:**
  - `expected item after doc comment` at EOF of extracted module (`vault_types.rs:219`) drops the whole module and cascades 100+ `E0425`/`E0432` errors into the parent file.
  - Private `static` (`SNAPSHOT_LOCK`) or struct field (`TemplateDef.body`) moved out of parent without `pub(crate)`.
  - `error[E0433]: cannot find type Ordering` after trimming `use std::sync::atomic::{AtomicU64, Ordering};` because `Ordering::Relaxed` was still used on a `pub(crate)` static (`BATCH_ZIP_SEQ`).
  - `error[E0425]: cannot find type BTreeMap` in newly created `pdf_edit_redact.rs` because `BTreeMap` was omitted from its header imports.
- **Fix:**
  1. Check last 4 lines of every extracted `.rs` file for trailing `///` doc comments.
  2. Mark moved `static`s and accessed fields `pub(crate)` (and explicitly `pub use` public structs/fns in parent instead of wildcard `pub use mod::*;` to avoid `E0364`/`E0365`).
  3. Only trim an import symbol when **every** symbol in that import line is absent from the remaining file (never trim `Ordering` just because `AtomicU64` moved).
  4. Verify every collection/std type (`BTreeMap`, `HashMap`, `HashSet`, `Mutex`, `Path`) used in the extracted module is explicitly imported in its header.

### 18. Unenabled `web_sys` Feature (`Window::navigator()` `E0599`)
- **Seen in:** `v0.9.99` (`run 53321196602`) and `v0.9.100` (`run 53323245570`, `frontend/src/pages/cleaner.rs:33`).
- **Symptom:** `error[E0599]: no method named 'navigator' found for struct 'Window' in the current scope` during `dx build` WASM bundle.
- **Fix:** Don't call `web_sys::Window::navigator()` unless `"Navigator"` is enabled in `frontend/Cargo.toml`. For Android SI vs desktop binary storage units, match the existing `home.rs` convention: `path.starts_with("/storage/")`.

### 19. `let` Statement Inside Dioxus `rsx!` `if let` Block
- **Seen in:** `v0.9.101` (`run 53324622996`, `frontend/src/pages/cleaner.rs:549`).
- **Symptom:** `error: expected identifier` pointing at `=` in `let x = ...;` directly inside `rsx! { if let Some(ref sc) = current_scan { let sc_is_android = ...; div { ... } } }`.
- **Fix:** Never put `let` bindings directly inside `rsx!` blocks; hoist above `rsx!` or call a small helper function inline (`"{fmt_bytes_unit(sc.total_bytes, is_android_scan_path(&sc.path))}"`).

---

## Pre-Push Checklist (Every Bump)
1. **Scan for dangling references** after any rename/removal.
2. **Brace/paren balance** on all modified `.rs` and `.css` files (`braces=0 parens=0`).
   - Known intentional baselines: `media_player.rs` (`braces=-1 parens=0`), `settings.rs` (`braces=0 parens=-2`).
3. **Python syntax check:** `python -m py_compile app.py` (plus any edited `.py` files).
4. **Update all 10 version files** + increment `versionCode` by `+1` in `android/app/build.gradle.kts` (`about.rs`, NOT `tutorial.rs`) — use `python scripts/bump_version.py 0.9.100 --changelog` (continue `0.9.100+` patch series like Dioxus/FastAPI):
   - `.github/workflows/release.yml`
   - `CHANGELOG.md`
   - `README.md`
   - `android/app/build.gradle.kts`
   - `android/core-rs/src/system.rs`
   - `android/core-rs/tests/parity_system_and_guard.rs`
   - `backend/routers/system.py`
   - `frontend/src/pages/settings.rs`
   - `frontend/src/pages/about.rs`
   - `installer.iss`
5. **Run local sanity script:** `run_sanity.py` (checks version consistency, CSS/JS/Rust balance).
6. **Check CI after push:**
   ```powershell
   gh run list --limit 6
   gh run view <failed-run-id> --log-failed
   ```
