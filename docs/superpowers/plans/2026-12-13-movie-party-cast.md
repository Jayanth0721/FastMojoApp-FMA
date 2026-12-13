# Movie Party, Normal Wireless Cast & Projector Keep-Alive Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Implement separate zero-auth Normal Wireless Streaming (`/watch/{filename}`) and Host-controlled Movie Party (`/party/{party_id}`) with 5-minute expiring QR Code / 6-digit OTP join, WhatsApp/Telegram/Arattai sharing, YouTube-style LIVE catch-up indicator, Windows Projector keep-awake mode, unified Lost at Sea error fallback, and README/About documentation on branch `preview-lost-at-sea`.

**Architecture:** Extend FastAPI (`app.py`, `desktop.py`, `backend/routers/media.py`) with a thread-safe in-memory party & LAN-stream manager (`backend/services/party.py`), pure-Python ISO QR SVG generator (`backend/services/qr_svg.py`), SSE sync channel (`backend/services/storage_db.py`), and Windows `ctypes` `SetThreadExecutionState` keep-awake. Add standalone non-AppShell Dioxus routes `/watch/:filename` and `/party/:party_id` (`frontend/src/pages/watch_party.rs`) plus Movie Party / Wireless Cast controls inside `MediaPlayerModal` (`frontend/src/pages/media.rs`) using `LostAtSeaView` for stream/auth errors.

**Tech Stack:** FastAPI, Python 3.12 (`ctypes` Win32 API, SSE `StreamingResponse`), Dioxus 0.7 Rust/WASM (`web-sys`, `WakeLock`, `MediaSession`, `RemotePlayback`, `navigator.share`), CSS.

## Global Constraints
- Keep work strictly on branch `preview-lost-at-sea` (never merge to `main` or push release tag `v3.2.3.1`).
- Keep Normal Streaming (`/watch/...`) auth-free and separate from Movie Party (`/party/...`).
- Movie Party join QR tokens and 6-digit OTPs expire after strictly `300` seconds (`5` minutes); joined sessions continue watching smoothly after join until Host ends party.
- Only Host controls Play/Pause/Seek; guests control only local device volume (plus local pause/resume with one-tap `LIVE` snap-to-host) and see YouTube-style `● LIVE` vs `○ -MM:SS · Sync to LIVE`.
- Projector Mode sets Windows `SetThreadExecutionState` to inhibit idle sleep while silencing/hiding host video/audio until **Stop Streaming** clears it.
- Keep desktop LAN sharing safe: localhost/`testclient` retains full access while `FASTMOJO_DESKTOP_LAN_LOCK=1` restricts non-localhost requests to `/watch/...`, `/party/...`, `/api/party/...`, `/api/watch/...`, `/assets/*`, `/static/*`, and explicitly shared `/uploads/<file>` unless Full LAN Mode is opted in.
- Display `LostAtSeaView` when `/watch`, `/party`, OTP/QR join, or video playback hits an error or stopped state.
- Run `rustfmt` on all edited Rust files, pass `python -m unittest discover -s tests -v`, pass GitHub Actions WASM CI on `preview-lost-at-sea`, and check `impeccable detect` cleanly.

## Review Focus
- **Expired / invalid 5-minute join token or OTP:** Guest submitting wrong OTP (`401`) or expired/stopped code (`410`) stays blocked from media `/uploads/...` and sees Lost at Sea / clear retry UI rather than 500 or leaked file URL.
- **Unauthorized guest hijacking Host controls:** Guest calling `POST /api/party/{id}/control` without `host_secret` returns `403`, never altering `is_playing` or `position_sec` for others.
- **Desktop LAN safety under `FASTMOJO_DESKTOP_LAN_LOCK=1`:** Remote LAN IP requesting `/api/vault/list` or `/api/settings` returns `403` unless unlocked, while authorized `/party/{id}` guest cookie streams `/uploads/{file}` cleanly with HTTP `206` ranges.
- **Windows Keep-Awake cleanup:** Stopping party or disabling Projector Mode restores Windows execution state (`ES_CONTINUOUS` reset) so the laptop does not stay stuck awake indefinitely.
- **QR SVG & Arattai share safety:** QR generator handles typical LAN & Host URLs cleanly with valid `<svg>` modules, and Arattai button never uses broken `wa.me` links—falling back cleanly to OS `navigator.share` / clipboard copy.

---

### Task 1: QR SVG Encoder, Party & Keep-Awake Service, Desktop LAN Guard
- [ ] Write `backend/services/qr_svg.py`: pure-Python Byte-mode QR encoder (Versions 1-8, Level M, Reed-Solomon ECC + 8-mask selection) returning crisp inline `<svg>` XML.
- [ ] Write `backend/services/party.py`: thread-safe Normal LAN stream registry, Movie Party store (`300s` QR/OTP expiry, monotonic live clock calculation, host control auth, viewer cookie validation), LAN IPv4 detection, Windows `ctypes` `SetThreadExecutionState` Projector Keep-Awake toggle, and active-file authorization check.
- [ ] Update `desktop.py` & `app.py`: bind `0.0.0.0` in `desktop.py` with `FASTMOJO_DESKTOP_LAN_LOCK=1`, relax LAN same-subnet origin CORS cleanly, and enforce non-localhost stream/party isolation when `FASTMOJO_DESKTOP_LAN_LOCK=1` (while keeping localhost/`testclient` and normal `uvicorn --host 0.0.0.0` unrestricted).
- [ ] Add unit tests in `tests/test_party_streaming.py` verifying QR SVG generation, 5-min expiry (`mock.patch`), OTP rejection, host-only control enforcement, LAN isolation lock, live clock math, and Projector keep-awake reset.
- [ ] Run `.venv\Scripts\python.exe -m unittest tests.test_party_streaming -v` -> verify PASS.

### Task 2: Media Party & Normal Cast API Endpoints
- [ ] Update `backend/routers/media.py` and `backend/services/media.py`:
  - `POST /api/stream/normal/enable` & `GET /api/watch/{filename}` (zero-auth LAN normal stream metadata + LAN IP + QR SVG).
  - `POST /api/party/create`, `GET /api/party/{party_id}/info`, `POST /api/party/{party_id}/join`, `GET /api/party/{party_id}/state`, `POST /api/party/{party_id}/control`, `GET /api/party/{party_id}/events` (SSE).
  - `POST /api/system/projector` in `backend/routers/system.py` for host keep-awake state.
  - Ensure `/uploads/{filename}` supports party viewer cookie verification cleanly under `FASTMOJO_DESKTOP_LAN_LOCK=1`.
- [ ] Expand `tests/test_party_streaming.py` to test full FastAPI TestClient endpoints (`/api/stream/normal/enable`, `/api/party/*`, SSE header/connect, cookie streaming).
- [ ] Run `.venv\Scripts\python.exe -m unittest discover -s tests -v` -> verify all tests PASS.

### Task 3: Dioxus Frontend API, Stream-Only `/watch` & `/party` Pages, Media Modal & LostAtSea Fallback
- [ ] Update `frontend/src/api/types.rs` and `frontend/src/api/client.rs` with Normal Stream, Movie Party, and Projector types/calls.
- [ ] Create `frontend/src/pages/watch_party.rs` and export in `frontend/src/pages/mod.rs` + routes in `frontend/src/app.rs` outside `AppShell`:
  - `WatchStream`: clean zero-auth video player, Chrome Cast (`video.remote.prompt()`), WakeLock, `LostAtSeaView` on missing/broken video.
  - `MoviePartyView`: 5-min QR auto-join or 6-digit OTP entry screen; expired/stopped/invalid redirects cleanly to `LostAtSeaView`; guest video stage locks Seek/global Play-Pause, offers local device Volume + local Pause toggle + YouTube-style **`● LIVE`** / **`○ -MM:SS · Sync to LIVE`** catch-up button synced via `EventSource` SSE + `WakeLock` + `MediaSession` call recovery.
- [ ] Update `frontend/src/pages/media.rs`:
  - Add separate **`Wireless Cast`** (zero-auth LAN + browser Cast) and **`Movie Party`** host drawers/modals inside `MediaPlayerModal` with QR/OTP toggle, 5:00 timer, WhatsApp / Telegram / Arattai (`navigator.share` + copy) / Copy share actions, **Projector Mode (Silent Background)** toggle + Stop Streaming button, Host playback sync hooks, and `LostAtSeaView` fallback if `<video>` `onerror` fails on primary stream.

### Task 4: Styling, README.md & About Section, Format, CI WASM Build & Verification
- [ ] Style Movie Party modal, live indicator, QR card, social share tiles, and silent Projector banner in `frontend/assets/app.css`.
- [ ] Update `README.md` (Normal Wireless Stream, Movie Party with QR/OTP + WhatsApp/Telegram/Arattai, Projector Keep-Alive, Lost at Sea preview error handling) and `About FastMojoApp` in `frontend/src/pages/settings.rs` (including fixing `Dioxus 0.6` -> `Dioxus 0.7`).
- [ ] Run `rustfmt --edition 2021` on all modified Rust files, verify `impeccable detect` cleanly, run `python -m unittest discover -s tests -v`.
- [ ] Commit & push to `preview-lost-at-sea`, verify GitHub Actions WASM build succeeds, pull built bundle (`git pull --no-edit origin preview-lost-at-sea`), re-run tests, and restart local preview server on `http://127.0.0.1:8000` (binding `0.0.0.0:8000` so mobile/TV testing on Wi-Fi works immediately!).
