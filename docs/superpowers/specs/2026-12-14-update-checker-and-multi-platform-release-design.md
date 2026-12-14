# Weekly Update Checker & Multi-Platform Release Design

- **Date:** 2026-12-14
- **Version target:** `v3.2.4.0` (`versionCode = 3240`)

## Intent
Check GitHub Releases at most once every 7 days and show a non-intrusive popup on both Windows Desktop and Android when a newer release exists, while publishing both Windows and Android assets together on `v*` releases.

## Approved Approaches
- **Update check transport:** Backend `GET /api/system/check-update` in both FastAPI (`backend/routers/system.py`) and Rust Axum (`android/core-rs/src/system.rs`), avoiding WebView CORS issues and returning the right platform asset automatically (`windows` → `FastMojoApp-Setup.exe`, `android` → `FastMojoApp-Android-arm64.apk`). Fails silently offline (`checked_ok: false`).
- **Scheduling & UI:** Shared Dioxus popup modal (`frontend/src/components/update_modal.rs`) + `localStorage` (`fma_update_last_check_ms`, `fma_update_skipped_version`) triggered 3s after backend health succeeds once every 7 days, plus a manual **Check for Updates** button in Settings → About.
- **Download action:** External link (`target="_blank" rel="noopener noreferrer"`) to the validated `https://` release asset URL — Windows opens browser, Android `WebView` delegates to `ACTION_VIEW` via `shouldOverrideUrlLoading`.
- **Android release asset fallback:** `.github/workflows/release.yml` publishes signed `FastMojoApp-Android-arm64.apk` (+ `.aab`) when all 4 signing secrets exist, otherwise falls back to debug-signed APK renamed `FastMojoApp-Android-arm64.apk` so Android users can install immediately.

## Non-Goals
- Silent auto-download / self-installing binaries (avoids SmartScreen / `REQUEST_INSTALL_PACKAGES` risk).
- LAN exposure of `/api/system/check-update` (stays loopback-only behind `lan_privacy_guard`).
