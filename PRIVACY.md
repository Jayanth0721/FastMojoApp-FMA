# FastMojoApp (FMA) Privacy Policy

**Effective Date:** January 2, 2027  
**Repository:** https://github.com/Jayanth0721/FastMojoApp-FMA  
**License:** AGPL-3.0-only  
**Contact / Support:** https://github.com/Jayanth0721/FastMojoApp-FMA/issues

FastMojoApp is an offline-first, open-source media player, file and PDF studio, and Markdown knowledge vault. **FastMojoApp has no developer-operated cloud servers, no user accounts, no advertising, and no telemetry or analytics tracking.** All processing, storage, and sharing features operate locally on your device or directly on your local network when you explicitly start them.

---

## 1. What Content and Metadata Is Stored Locally

FastMojoApp stores data solely on your own device (in the app's local storage directories and user-selected folders):

- **Media & User Files:** Videos, audio, images, documents, archives, PDFs, and converted/compressed outputs that you open, import, upload into the local library, or generate.
- **Markdown Vault Content:** Notes, attachments, folder structure, and metadata stored in your local `vault/` directory.
- **Application Settings & Index Metadata:** Preferences (theme, gesture shortcuts, playback options, optional NAS/WebDAV server profiles), favourites, local file index records (paths, sizes, timestamps, codecs/durations, media IDs), and recent-item lists stored locally in SQLite and/or browser/WebView `localStorage`.
- **Caches & Derived Files:** Generated image/document thumbnails, PDF page previews, Office slide assets, and remuxed/downmixed audio-track MP4 caches (e.g., AC3/EAC3 stereo AAC downmix cache).

No personal content or metadata is transmitted to the developer.

---

## 2. Retention and Deletion

- **User-Controlled Retention:** Files, vault notes, settings, and outputs remain on your device until you move them to Trash, delete them, or uninstall the application.
- **Trash (Soft Delete) & Permanent Delete:** Deleted items moved to Trash remain there until you choose to restore them or permanently delete them individually or via empty/delete-all actions.
- **Automatic Cache Pruning:** Derived thumbnail and preview caches are bounded locally with LRU eviction (e.g., capped disk cache size and item count) so temporary caches do not grow unbounded.
- **Deleting All App Data:** Uninstalling FastMojoApp (or deleting its local data directory) removes app-managed databases, caches, and settings. Original files in user-owned folders (e.g., Photos, Downloads, Documents) remain under your OS control.

---

## 3. LAN Transfer, Casting, and Movie Party (Recipients & Access Controls)

FastMojoApp includes optional **local-network-only** sharing features. None of these features send your files to developer-controlled servers or public cloud relays.

- **Explicit User Initiation:** Sharing only begins when you explicitly tap/start a transfer, cast stream, or Movie Party session for selected files.
- **Recipients:** Only devices on the same local network (or reachable via an address you explicitly share) that possess the session URL/QR code and required credentials can access the shared file or stream.
- **LAN QR / PIN Transfer:**
  - Protected by a generated session ID and PIN.
  - Enforces **brute-force lockout** after repeated invalid PIN attempts.
  - Restricts served files strictly to the files you selected for that session, with path-traversal guards.
- **Normal Casting / LAN Streaming:**
  - Serves only the specific media file you choose to stream.
  - Host-only management, filesystem, vault, cleaner, and local-device APIs remain blocked to remote LAN clients.
- **Movie Party:**
  - Uses time-limited **5-minute OTP / QR pairing**, a separate **host secret** (for playback/session control), and per-viewer **viewer tokens/cookies**.
  - Remote viewers can access only the authorized Movie Party media stream and cannot browse your files, vault, or other device data.

---

## 4. Logs and Temporary Data

- **Local Diagnostics Log:** FastMojoApp keeps a local, in-memory ring buffer of up to 200 recent errors/events inside Settings for troubleshooting. Logs are never uploaded automatically. If you choose to file a GitHub issue, you decide what (if any) excerpt to paste.
- **Temporary Processing Files:** File conversions, PDF operations, archive extraction, media uploads, and audio-track remuxing write temporary files into local temp/cache directories. Temporary files are atomically replaced on success or cleaned up on failure/cancellation.

---

## 5. Update Checks, Telemetry, and Network Behavior

- **Telemetry / Analytics / Ads:** **None.** FastMojoApp does not collect usage telemetry, crash reports, advertising IDs, or behavioral analytics.
- **Update Checks:** FastMojoApp can check for new releases by making a direct **HTTPS** request to the public GitHub Releases API (`https://api.github.com/repos/Jayanth0721/FastMojoApp-FMA/releases/latest`). Only standard HTTP/TLS metadata (such as your IP address and User-Agent) is visible to GitHub as the hosting provider. No user files, library metadata, or vault notes are sent.
  - Downloaded update assets are restricted to HTTPS URLs from the official release payload and enforce maximum download-size caps.
- **Optional User-Configured Servers (NAS / WebDAV / Cloud):** If you explicitly add your own WebDAV, CasaOS, or NAS server URL and credentials, FastMojoApp connects directly to that user-specified server. Those credentials and transfers are governed by the server you chose.

---

## 6. Consent

- **Local-by-Default:** Installing and using FastMojoApp locally requires no account creation and shares nothing with other devices.
- **Opt-In Sharing & Network Actions:** LAN QR/PIN transfer, casting, Movie Party, and optional NAS/WebDAV connections require your explicit action inside the app.
- **OS Permissions:** On platforms that enforce runtime permissions (e.g., Android storage/MediaStore access), access to local folders, photos, videos, and audio is gated by standard operating-system permission prompts, which you may revoke at any time in system settings.

---

## 7. Security Controls

FastMojoApp implements defense-in-depth protections verified by automated tests:

- **Loopback-Only by Default:** CORS and sensitive API routes default to loopback (`127.0.0.1`, `localhost`, `::1`).
- **Fail-Closed LAN Privacy Guard:** When a remote LAN client connects, host-only endpoints (file manager, vault, trash, settings, local media indexing, etc.) return HTTP `403`.
- **Router-Level Local Guards:** Secondary router-level checks block unauthorized remote access even if middleware is bypassed.
- **Path Traversal & Filename Hardening:** Canonicalized path resolution and safe-filename validation reject `../`, encoded traversal tricks, and non-direct child access (including Trash restore/delete).
- **Resource & Import Caps:** Upload size caps (`413`), PDF item caps, update download size caps, and zip/ENEX archive hardening guard against oversized or malicious inputs.
- **Session Controls:** Movie Party OTP/host-secret/viewer-token isolation and PIN brute-force lockout for QR/PIN transfer.
- **Open-Source Auditability:** Full source code is publicly available under AGPL-3.0-only for independent review.

---

## 8. Children's Privacy

FastMojoApp does not operate accounts or collect personal information from users of any age.

---

## 9. Changes to This Policy

Updates to this policy are published at the same stable URL (`https://github.com/Jayanth0721/FastMojoApp-FMA/blob/main/PRIVACY.md`) and tracked in git history. Material changes affecting data handling, sharing, or network behavior will be reflected here with an updated effective date.
