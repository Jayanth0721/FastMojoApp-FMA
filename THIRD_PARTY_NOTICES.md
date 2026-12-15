# Third-Party Notices

FastMojoApp is licensed under the **GNU Affero General Public License v3.0 (AGPL-3.0)** — see [LICENSE](LICENSE).

This application uses or bundles third-party software under their own licenses, including:

## Copyleft / Source-Offer Components

- **PyMuPDF (`pymupdf`)** — Windows backend (`pyproject.toml`)
  - License: GNU AGPL-3.0 (commercial license also available from Artifex Software).
  - Upstream: https://github.com/pymupdf/PyMuPDF
- **FFmpeg & FFprobe**
  - **Windows release builds** (`.github/workflows/release.yml`, `choco install ffmpeg`, bundled via `build_windows_exe.ps1`): redistributed as external executables installed from Chocolatey's `ffmpeg` package (commonly GPLv3 builds; run `ffmpeg -version` and `ffmpeg -L` to inspect the exact build license). Source code and build details are available at https://ffmpeg.org/download.html and via the upstream package metadata.
  - **Android optional build script** (`android/native-libs/build_ffmpeg_android.sh`): built with LGPL-only flags (`--enable-gpl` and `--enable-nonfree` are explicitly disallowed). Source: https://ffmpeg.org/releases/

## Permissive / Other Components

- **PDFium** (`libpdfium.so`, Android PDF engine, `chromium/8206` via `android/native-libs/build_pdfium_android.sh`)
  - License: Apache-2.0 / BSD-style (with Chromium/PDFium third-party notices).
  - Upstream: https://pdfium.googlesource.com/pdfium/
- **Rust Frontend & Android Core** (`frontend/Cargo.toml`, `android/core-rs/Cargo.toml`)
  - Includes **Dioxus**, **Axum**, **Tokio**, **lopdf**, **image**, **pdfium-render**, **reqwest**, **serde**, and other crates — predominantly MIT and/or Apache-2.0. Exact per-crate license identifiers are recorded in each crate's manifest and `Cargo.lock`.
- **AndroidX & Kotlin Host Dependencies** (`android/app/build.gradle.kts`)
  - `androidx.core`, `androidx.appcompat`, `androidx.activity`, `androidx.webkit`: Apache-2.0.
  - `com.google.mlkit:text-recognition:16.0.1` (Google ML Kit on-device OCR): Google ML Kit Terms of Service (https://developers.google.com/ml-kit/terms).
- **Python Backend Packages** (`pyproject.toml`)
  - Includes **FastAPI**, **Uvicorn**, **PyWebView**, **Pillow**, **pypdf**, **python-docx**, **python-pptx**, **ReportLab**, **XlsxWriter**, **Markdown**, **httpx**, and others — see each installed package's `METADATA` / license file (note `pymupdf` above is AGPL-3.0).

## Corresponding Source

Source code for FastMojoApp (including network-accessible LAN / Movie Party server components under AGPL-3.0 §13) is published at:
https://github.com/Jayanth0721/FastMojoApp-FMA

> Note: This file summarizes major dependencies for convenience and is not a substitute for formal legal review.
