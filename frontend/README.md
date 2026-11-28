# FastMojoApp – Dioxus Frontend

Cross-platform Rust/WASM and desktop frontend for FastMojoApp, styled with the **"Neon Aurora"** design system (glassmorphism, vibrant gradients, animated glowing borders, and dark-first aesthetics). Built with **Dioxus 0.7.10**, custom CSS (zero Tailwind or heavy JS frameworks), and crisp inline SVG icons.

## Quick Start

### Prerequisites
- **Rust stable (MSVC on Windows)** – [rustup.rs](https://rustup.rs)
- **Visual Studio 2022 Build Tools** with "Desktop development with C++" workload
- **Web target** – `rustup target add wasm32-unknown-unknown`
- **Node.js not required** – pure Rust/WASM toolchain

### Install Dioxus CLI (one-time)
```bash
cd FastMojoApp/frontend

# Use project-local target directory and install to .tools/
CARGO_TARGET_DIR="../.build/cargo-target" \
cargo install dioxus-cli --version 0.7.10 --locked --root "../.tools/dioxus"
```

The CLI executable resides at `FastMojoApp/.tools/dioxus/bin/dx.exe`.

### Development

**Web (WASM) – hot reload**
```bash
../.tools/dioxus/bin/dx serve --web
```
Opens at `http://localhost:8080`. `Dioxus.toml` proxies `/api/*` to `http://127.0.0.1:8000/api`.

**Desktop (native WebView window) – hot reload**
```bash
../.tools/dioxus/bin/dx serve --desktop
```

### Production Build

```bash
# Web static output (copied into backend static SPA distribution)
../.tools/dioxus/bin/dx build --web --release
# Output: frontend/target/dx/fastmojo-ui/release/web/public/

# Desktop release
../.tools/dioxus/bin/dx build --release
# Output: frontend/target/dx/fastmojo-ui/release/windows/app/fastmojo-ui.exe
```

## Project Structure

```text
frontend/
├── Cargo.toml           # Rust package manifest (default = desktop, target-conditional web-sys)
├── Dioxus.toml          # Dioxus CLI config, web proxy, bundle output
├── assets/
│   ├── app.css          # Neon Aurora design system (glassmorphism, tokens, animations)
│   └── index.html       # Dioxus HTML shell template
├── src/
│   ├── main.rs          # Application entrypoint
│   ├── app.rs           # Root component, router configuration, theme/health contexts
│   ├── api/
│   │   ├── mod.rs       # Client & types re-exports, use_api_client hook
│   │   ├── client.rs    # Typed reqwest client for Media, Convert, Vault, System
│   │   └── types.rs     # Serde models matching FastAPI JSON responses
│   ├── components/
│   │   ├── mod.rs       # Exports
│   │   ├── icons.rs     # 37 crisp inline SVG icons (IconKind enum + Icon component)
│   │   ├── logo.rs      # Animated 3D cube with 3 orbit rings & floating particles
│   │   ├── shell.rs     # AppShell with glassmorphic topbar, gradient lines, status pill
│   │   └── toast.rs     # Toast notification state & glassmorphic viewport
│   └── pages/
│       ├── mod.rs       # Page exports
│       ├── home.rs      # Hero with floating orbs, live stats bar, feature cards
│       ├── media.rs     # Media studio (grid/list, filters, seek player, image tools)
│       ├── convert.rs   # Document converter with drag & drop, history management
│       ├── vault.rs     # Markdown vault, live split preview, wikilinks, SVG graph
│       └── settings.rs  # Appearance switch, backend diagnostics, storage paths
└── README.md
```

## Workspaces & Visual Features

1. **Neon Aurora UI System**
   - Dark-first space navy backdrop with cyan and violet accents
   - Dual-layer glassmorphism (`backdrop-filter: blur(16px)`)
   - Animated floating gradient orbs, background mesh, and rotating conic-gradient card borders
   - Animated 3D cube emblem with triple orbital rings and particle glow
   - Smooth slide-in glass toast alerts and interactive status pills

2. **Media Studio (`media.rs`)**
   - Category filtering (All, Video, Audio, Images) with real-time counters
   - File search, size/type/name sorting, and grid/list view toggles
   - Built-in modal media player supporting video seeking, audio waveform card, and image zoom/rotate
   - File rename, delete, and download operations wired to backend

3. **Document Converter (`convert.rs`)**
   - Dioxus 0.7 `FileData` drag-and-drop & browse upload zone
   - Automatic format detection (`PDF → DOCX` / `DOCX → PDF`)
   - Real-time backend capability badges
   - Converted output history with instant download and removal

4. **Knowledge Vault (`vault.rs`)**
   - Recursive collapsible directory and note tree
   - Real-time search across paths and Markdown contents
   - Live Edit, Split, and Preview modes
   - Safe Markdown rendering with automatic `[[wikilink]]` extraction and clickable backlink pills
   - Interactive SVG Knowledge Graph displaying notes and wikilink connections
   - `Ctrl+S` keyboard shortcut with unsaved status indicators

5. **Settings & Diagnostics (`settings.rs`)**
   - Instant Light/Dark segmented control with localStorage persistence in WASM
   - Diagnostics for PDF conversion, DOCX conversion, FFprobe, and Pillow
   - Absolute filesystem storage directories overview
