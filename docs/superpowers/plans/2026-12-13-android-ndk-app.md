# FastMojoApp Standalone Android APK (Rust + C/C++ NDK) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` or `superpowers:executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a 100% offline-capable standalone Android `.apk` / `.aab` inside an isolated `android/` directory in this repository, reusing the compiled Dioxus WASM UI (`frontend/dist/public`) without modifying the shipped Windows desktop release (`v3.2.3.1`).

**Architecture:** An Android Kotlin shell (`android/app/`) starts an embedded Rust HTTP server (`android/core-rs/` compiled via `cargo-ndk` into `libfastmojo_core.so`) on `127.0.0.1:<port>` (or `0.0.0.0:<port>` with LAN stream guard when Wireless Cast / Movie Party is active) and loads that local origin directly inside `android.webkit.WebView`. Because `frontend/src/api/client.rs` (`ApiClient::new`) resolves `window.location.origin`, all Dioxus pages, `/uploads/*` HTTP 206 byte-range video streams, Movie Party SSE/cookies, and Canvas tools work unchanged while heavy document/media processing runs locally in Rust + C/C++ NDK libraries (`MuPDF`, minimal `FFmpeg`, `stb_image`/`image`, `zip`/`tar`, and Kotlin Google ML Kit OCR).

**Tech Stack:** Rust (`axum`, `tokio`, `rusqlite`, `serde`, `pulldown-cmark`, `zip`, `tar`, `flate2`, `xz2`, `sevenz-rust`, `rust_xlsxwriter`, `jni`), C/C++ NDK (`MuPDF` for PDF render/redact/forms/AES-256, trimmed `FFmpeg` + `ffprobe` for media transcode/trim/tracks), Kotlin (`AndroidX WebView`, Storage Access Framework `ACTION_OPEN_DOCUMENT`, `ForegroundService` + `PARTIAL_WAKE_LOCK` + `MediaSession`, Google ML Kit Text Recognition), Gradle 8.x + `cargo-ndk`, GitHub Actions CI.

## Global Constraints
- Keep `main` desktop Python code (`app.py`, `desktop.py`, `backend/`, `pyproject.toml`, `build_windows_exe.ps1`) untouched; isolate all new runtime code inside `android/` and CI inside `.github/workflows/build-android.yml`.
- Do all development on a dedicated branch (`feat/android-ndk-app`) or worktree created from `main`.
- Match exact JSON request/response schemas defined in `frontend/src/api/types.rs` and `frontend/src/api/client.rs` so zero frontend API breaks occur.
- Enforce desktop LAN privacy parity: when binding `0.0.0.0:<port>` for Cast / Movie Party, reject non-`127.0.0.1` requests to `/api/vault/*`, `/api/convert/*`, `/api/pdf/*`, `/api/cloud/*`, and `/api/settings` with HTTP `403` unless the user opts into `lan_full_access`.
- Keep all dependencies 100% offline at runtime after APK installation (no required cloud backend, no Termux).
- **Confirmed Bundle Strategy:** Ship **Full `arm64-v8a` APK** as primary offline build (~`30–46 MiB` est. including C/C++ `MuPDF` + trimmed `FFmpeg`) plus `.aab` / optional universal multi-ABI build in CI.
- **Confirmed Execution Approach:** **Subagent-driven** (`superpowers:subagent-driven-development`) with isolated git worktree (`.worktrees/feat-android-ndk-app`), dedicated implementer subagent + spec/quality reviewer gate per task, and TDD test suite first.
- Ship split-ABI APKs (`arm64-v8a` primary + optional `universal` / `.aab`) to keep user downloads small; never hardcode debug signing keys in version control.

## Review Focus
- **WebView File Picker & Download Failure:** `<input type="file">` and `/api/convert/download/...` fail silently in default Android `WebView` unless `WebChromeClient.onShowFileChooser` (SAF) and `DownloadListener` (`MediaStore` / Downloads writer) are wired and tested with spaces/Unicode filenames.
- **Scoped Storage Path Traversal & URI Permissions:** Android `content://` URIs must copy/stream cleanly into app sandbox `filesDir` via `safe_resolve` checks without allowing `..` traversal or leaking arbitrary files over LAN HTTP.
- **Movie Party / Projector Sleep & Call Interruptions:** Android throttles background sockets and pauses `<video>` / server streams under Doze or phone calls unless `ForegroundService` (`mediaPlayback`) + `PARTIAL_WAKE_LOCK` + `WifiLock` hold active until **Stop Streaming** releases them.
- **Native `.so` Symbol & Architecture Mismatch:** Missing `16 KB` page alignment or missing C++ runtime (`libc++_shared.so`) crashes on Android 14/15 (`UnsatisfiedLinkError` on load); CI must verify `readelf -d` / `.so` packaging per ABI.
- **Heavy PDF / Large Video Memory Pressure (OOM on Phone):** Loading multi-hundred-MB videos into `Vec<u8>` or full-resolution all-page PDF bitmaps causes mobile OOM; `/uploads/*` must stream `tokio::fs::File` HTTP `206` chunks (`64 KB`–`256 KB` buffer) and PDF thumbnails must cap render scale (`72`–`96` DPI).

---

## Phased Execution Plan

### Task 1: Branch Setup, Plan Persistence & Gradle + `core-rs` Workspace Skeleton

**Files:**
- Create: `docs/superpowers/plans/2026-12-13-android-ndk-app.md`
- Create: `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/gradle.properties`, `android/app/build.gradle.kts`, `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/java/com/fastmojo/app/CoreBridge.kt`
- Create: `android/core-rs/Cargo.toml`, `android/core-rs/src/lib.rs`, `android/core-rs/src/config.rs`, `android/core-rs/src/server.rs`, `android/core-rs/src/system.rs`
- Test: `android/core-rs/tests/parity_system_and_guard.rs`, `tests/parity_media_and_party.rs`, `tests/parity_vault_and_cloud.rs`, `tests/parity_convert.rs`, `tests/parity_pdf_studio.rs`, `tests/perf_parity.rs`, `android/app/src/test/java/com/fastmojo/app/AndroidBridgeUnitTest.kt`

**Interfaces:**
- Produces Kotlin-to-Rust JNI functions:
  - `Java_com_fastmojo_app_CoreBridge_startServer(env, class, root_dir: String, web_dir: String, preferred_port: jint) -> jint`
  - `Java_com_fastmojo_app_CoreBridge_stopServer(env, class)`
  - `Java_com_fastmojo_app_CoreBridge_getLocalIp(env, class) -> jstring`
- Produces Rust test router factory: `fastmojo_android_core::server::build_app(state: AppState) -> axum::Router`.

- [x] **Step 1:** Create worktree `.worktrees/feat-android-ndk-app` on branch `feat/android-ndk-app` from `main` and commit this plan at `docs/superpowers/plans/2026-12-13-android-ndk-app.md`.
- [ ] **Step 2:** Write failing Rust TDD parity & performance integration tests matching all desktop endpoints (`tests/parity_system_and_guard.rs`, `tests/parity_media_and_party.rs`, `tests/parity_vault_and_cloud.rs`, `tests/parity_convert.rs`, `tests/parity_pdf_studio.rs`, `tests/perf_parity.rs`) plus Kotlin `AndroidBridgeUnitTest.kt` so feature parity and performance SLOs are pinned upfront.
- [ ] **Step 3:** Implement `Cargo.toml` (`cdylib` + `rlib`), `config.rs` (`WorkspaceDirs`, `safe_resolve` traversal guard), `system.rs` (`/api/health`, `/api/system/storage`, `/api/settings`, `/api/events`, `/api/system/projector`), `server.rs` (`build_app` with `501` unimplemented stubs for Tasks 3–6 routes + LAN privacy guard), and `lib.rs` (JNI lifecycle).
- [ ] **Step 4:** Verify `cargo test --manifest-path android/core-rs/Cargo.toml` compiles cleanly, `parity_system_and_guard` passes, and Tasks 3–6 parity/perf suites report crisp Red TDD failures (`501 Not Implemented`). Commit skeleton + full test suite on `feat/android-ndk-app`.

---

### Task 2: Kotlin Shell (`MainActivity`, SAF Bridge, Background `StreamingService`) & APK Boot Proof
- [ ] Implement `MainActivity.kt`, `StreamingService.kt`, `ShareCastBridge.kt`, `assets/web/` extraction, and `.github/workflows/build-android.yml` green debug APK CI build.

### Task 3: Rust Media Range Streamer, Zero-Auth Cast & Movie Party (`media.rs`, `party.rs`)
- [ ] Implement HTTP `206` chunked file streaming, Normal Cast `/api/watch/*`, Movie Party (`300s` QR/OTP, host-only controls, SSE, projector wake lock) making `parity_media_and_party` + streaming perf SLOs pass.

### Task 4: Knowledge Vault, Keep Notes, Cloud WebDAV & Backup (`vault.rs`, `cloud.rs`)
- [ ] Implement Vault tree/CRUD/search/snapshots/Keep/tags/daily/templates/ENEX/backup & WebDAV client making `parity_vault_and_cloud` + 500-note search perf SLO pass.

### Task 5: File Studio — Data, Subtitles, Archives, Images & Document/FFmpeg Converters (`convert_*.rs`)
- [ ] Implement pure-Rust data/subtitle/archive/image/doc converters + trimmed C/C++ `FFmpeg` NDK build making `parity_convert` + conversion throughput SLOs pass.

### Task 6: PDF Studio (C/C++ `MuPDF` NDK + `lopdf` + Kotlin ML Kit Offline OCR) (`pdf_*.rs`)
- [ ] Implement C/C++ `MuPDF` NDK bindings + `lopdf` + `PdfOcrBridge.kt` making `parity_pdf_studio` + 20-page thumbnail/render memory SLOs pass.

### Task 7: Split-ABI Release Signing CI, Real-Device Verification & Size Audit
- [ ] Build signed/split `arm64-v8a` & universal APKs + `.aab`, audit exact final download sizes, and verify real Android phone parity checklist.
