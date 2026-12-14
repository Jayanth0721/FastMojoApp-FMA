# FastMojoApp Android Real-Device Verification Checklist

Target matrix: Android 8.0 (API 26) through Android 15 (API 35), including at least one **16 KB page-size** device or emulator (`arm64-v8a`).

## Release Signing & Optional CI Inputs

Configure these four GitHub Repository Secrets to produce signed release APK/AAB artifacts in `.github/workflows/build-android.yml` (never commit `.jks`, `.keystore`, `keystore.properties`, or passwords):

| Secret Name | Purpose |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | Base64-encoded release keystore (`.jks` / `.keystore`), decoded to `$RUNNER_TEMP/release.jks` and deleted in an `if: always()` cleanup step |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore store password (`ANDROID_KEYSTORE_PASSWORD`) |
| `ANDROID_KEY_ALIAS` | Signing key alias (`ANDROID_KEY_ALIAS`) |
| `ANDROID_KEY_PASSWORD` | Signing key password (`ANDROID_KEY_PASSWORD`) |

When all four secrets are omitted, CI still runs R8 (`isMinifyEnabled = true`) and resource shrinking (`isShrinkResources = true`) and emits unsigned release artifacts. If only 1–3 secrets are configured, CI fails fast to prevent accidental partial-signing misconfigurations.

### `workflow_dispatch` Inputs
- **`include_ffmpeg`** (default `false`): Builds and caches stripped LGPL `arm64-v8a` `libffmpeg.so` and `libffprobe.so` via `android/native-libs/build_ffmpeg_android.sh`, verifies 16 KB ELF `PT_LOAD` alignment, and bundles them into the APK/AAB.
- **`build_universal`** (default `false`): Reserved for future multi-ABI builds. **Current CI artifacts are `arm64-v8a`-only** (`libfastmojo_core.so`, `libpdfium.so`, and optional `libffmpeg.so`/`libffprobe.so`); setting `build_universal=true` fails fast in CI until `armeabi-v7a`/`x86_64` native builds are added, preventing `UnsatisfiedLinkError` on non-`arm64-v8a` devices. Locally, `android/app/build.gradle.kts` keeps `splits.abi.isUniversalApk = false` unless `-Pfastmojo.universal=true` is paired with multi-ABI `-Pfastmojo.abis`. `bundleRelease` always runs **without** `-Pfastmojo.splits` to satisfy AGP bundle validation.

---

## 1. Install, 16 KB Page-Size & WebView Boot
- [ ] Verify APK/AAB passes 16 KB ELF `PT_LOAD` alignment check in CI for `libfastmojo_core.so` and `libpdfium.so` (plus `libffmpeg.so`/`libffprobe.so` when `include_ffmpeg=true`).
- [ ] Fresh install `app-release.apk` (or Play-delivered `app-release.aab`) on API 26, API 29–34, and API 35 (16 KB page-size). Confirm zero `dlopen`/alignment crashes on launch.
- [ ] Confirm cold boot extracts `assets/web/` cleanly and loads `http://127.0.0.1:<port>/` with no blank screen or console errors.
- [ ] Force-stop and relaunch (warm boot): confirm assets load immediately without re-extraction stalls.
- [ ] Upgrade install over an existing build: confirm Vault notes, settings, and staged media persist across app updates.
- [ ] Verify R8 release build keeps `CoreBridge` JNI callbacks (`onProjectorKeepAwakeChanged`, `runOfflineOcr`), `PdfOcrBridge`, `MainActivity`, `StreamingService`, `ShareCastBridge`, and ML Kit Text Recognition intact.

## 2. SAF Picker & Downloads Export
- [ ] Trigger `<input type="file">` picker for PDF, PNG, MP4, and `*/*` (ensure wildcard never hides valid files).
- [ ] Import files containing Unicode characters, spaces, and punctuation (e.g., `Résumé 2026 — test.pdf`); verify sanitized names and zero path-traversal errors.
- [ ] Trigger multi-file selection where supported (`MODE_OPEN_MULTIPLE`).
- [ ] Export/download via `http://127.0.0.1:<port>/...`, `data:`, and large `blob:` downloads:
  - [ ] Android 10+ (API 29+): saved cleanly via `MediaStore.Downloads` with no storage permission prompt.
  - [ ] Android 8–9 (API 26–28): prompts for `WRITE_EXTERNAL_STORAGE` once, saves to public `Downloads`, and appears in Files/MediaStore after scan.
- [ ] Verify deny-permission path shows toast gracefully without crashing or leaking temp `.part` files.

## 3. Wireless Cast & Movie Party (Zero-Auth + Lock Survival)
- [ ] Start Wireless Cast / Movie Party; confirm QR SVG/code and 5-minute OTP expire and rotate correctly on host.
- [ ] Join from a second phone/laptop browser on the same Wi-Fi (no account login required); verify guest controls cannot invoke host-only actions (`/api/party/{party_id}/control` enforcement).
- [ ] Verify persistent foreground notification (`mediaPlayback`) appears with active `PARTIAL_WAKE_LOCK`, `WifiLock`, and `MediaSession`.
- [ ] Lock the host screen for 5+ minutes during active streaming; verify playback/sync stays alive without socket drops.
- [ ] Receive and end an incoming phone call during active streaming; confirm stream recovers cleanly or pauses/resumes without crashing.
- [ ] Tap **Stop Streaming** on the notification; verify `StreamingService` stops, WakeLock/WifiLock release, `MediaSession` deactivates, and `projector_enabled` resets cleanly.
- [ ] Verify native share sheet (`navigator.share` shim) shares Cast/Party URL cleanly via `WebMessageListener`.

## 4. LAN Privacy `403` Isolation
- [ ] Confirm `lan_full_access` defaults to `false`.
- [ ] From a non-loopback device on the same LAN, confirm HTTP `403` is returned for:
  - [ ] `/api/vault/*`
  - [ ] `/api/convert/*`
  - [ ] `/api/pdf/*`
  - [ ] `/api/cloud/*`
  - [ ] `/api/settings`
  - [ ] `/api/party/create`
- [ ] Confirm guest access remains allowed for `/health`, `/api/health`, `/api/watch/*`, and non-create `/api/party/*` endpoints.
- [ ] Toggle `lan_full_access` on (if supported) and back off; verify access updates immediately without restart.

## 5. Knowledge Vault
- [ ] Create/import 500 offline notes; verify `/api/vault/search` stays responsive with accurate matches.
- [ ] Create, edit, rename, and delete Keep notes across app restarts.
- [ ] Create and restore snapshots (`/api/vault/snapshots`, `/api/vault/snapshots/restore`).
- [ ] Export a note to HTML and PDF and verify saved Downloads output opens properly.
- [ ] Run WebDAV connection test (`POST /api/cloud/test/{provider}`), `PROPFIND` browse (`GET /api/cloud/browse/{provider}`), and one-way import into the local media library (`POST /api/cloud/import` -> `uploads`). *(Note: Vault round-trip WebDAV push/sync is not implemented on Android.)*

## 6. Format Wheel Conversions
- [ ] Data & spreadsheets: `CSV <-> XLSX`, `JSON <-> YAML <-> TOML <-> XML`.
- [ ] Subtitles: `SRT / VTT / ASS / SSA / SMI / LRC` round-trips preserving UTF-8 and timestamps.
- [ ] Archives: `ZIP / TAR.GZ / TAR.BZ2` create and extract without traversal vulnerabilities.
- [ ] Images: convert to `WEBP`, `JPG`, and `PDF` (single and multi-image).
- [ ] Documents: confirm supported document conversions succeed with readable output.
- [ ] Optional media (builds with `include_ffmpeg=true`): verify media transcode/trim/tracks via bundled LGPL `libffmpeg.so` / `libffprobe.so`, and verify non-FFmpeg builds fail gracefully with clear UI messaging.

## 7. PDF Studio (All 23 `/api/pdf/*` Endpoints)
- [ ] Core inspect/render: `/api/pdf/inspect`, `/api/pdf/render-page`, `/api/pdf/thumbnails`, `/api/pdf/search`, `/api/pdf/compare`, `/api/pdf/images-to-pdf` (confirm real PDFium rasterization and crisp thumbnails).
- [ ] Editing/assembly: `/api/pdf/merge`, `/api/pdf/organize`, `/api/pdf/split-zip`, `/api/pdf/page-numbers`, `/api/pdf/stamp-image`, `/api/pdf/annotate-text`, `/api/pdf/apply-cards`, `/api/pdf/markup`, `/api/pdf/compress`, `/api/pdf/standards`, `/api/pdf/guided-pipeline`.
- [ ] Security & redaction: `/api/pdf/security-meta` — verify AES-256 lock/unlock with correct/wrong passwords and confirm structural redaction permanently removes underlying text from search/extraction.
- [ ] Forms: `/api/pdf/forms/inspect`, `/api/pdf/forms/apply`.
- [ ] Signatures: `/api/pdf/cert/sign`, `/api/pdf/cert/inspect` — verify valid ECDSA signature passes and a byte-modified PDF fails tamper verification.
- [ ] Offline OCR: `/api/pdf/ocr` with **Airplane Mode ON** — verify bundled Google ML Kit Latin model returns recognized text with no network access.

## 8. Post-Build Size Audit Sign-Off
- [ ] Record exact measured CI byte sizes from the **Size Audit** workflow step for `app-debug.apk`, `app-release*.apk`, and `app-release.aab`.
- [ ] Review top-15 largest zip entries in each artifact to confirm no stray debug symbols, duplicate `.so` files, or unstripped assets regressed bundle size.
