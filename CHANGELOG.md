# Changelog

All notable changes to **FastMojoApp (FMA)** are documented in this file.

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
