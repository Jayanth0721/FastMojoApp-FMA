# Contributing to FastMojoApp (FMA)

Thank you for helping make **FastMojoApp** better! Everything in FastMojoApp is built to stay offline-first, fast, and private under the **GNU AGPLv3** license.

## Prerequisites

- **Python 3.12+** and [`uv`](https://docs.astral.sh/uv/) (for Python backend / desktop bundle)
- **Rust stable** + `wasm32-unknown-unknown` target (`rustup target add wasm32-unknown-unknown`)
- **Dioxus CLI** (`dx 0.7.10`) for rebuilding `frontend/` WASM assets
- **FFmpeg / FFprobe** (`ffmpeg` and `ffprobe` on `PATH` for media track inspection & conversion)
- *(Optional, Android)* **Android SDK Platform 35**, **NDK r27**, `cargo-ndk`, and **JDK 17**

## Local Development Setup

### 1. Run Web / Backend Server

```powershell
uv sync --frozen
cd frontend
dx build --release
cd ..
uv run uvicorn app:app --host 127.0.0.1 --port 8000
```

### 2. Run Desktop App (Python Shell or Native Rust Core)

```powershell
# Python + PyWebView desktop shell
uv run python desktop.py

# Native Rust core-rs + wry desktop shell
cargo run -p fastmojo-desktop-rs
```

### 3. Run Checks & Tests Before Opening a PR

```powershell
# Python backend unit tests
.venv\Scripts\python.exe -m unittest discover -s tests -v

# Rust workspace & frontend typecheck
cargo check --manifest-path Cargo.toml
cargo check --manifest-path frontend/Cargo.toml

# Rust core unit & parity tests
cargo test -p fastmojo_core
```

## Pull Request Guidelines

1. Keep changes focused and modular — avoid unrelated formatting or generated files in diffs.
2. Add or update unit tests in `tests/` or `android/core-rs/tests/` for any new API behavior or bug fix.
3. Verify both Python tests and `cargo check` pass with zero errors.
4. Preserve existing comments and license headers unless your change updates that logic.
5. By submitting a pull request, you agree that your contributions are licensed under the **GNU Affero General Public License v3.0 (AGPL-3.0)** — see [`LICENSE`](LICENSE).
