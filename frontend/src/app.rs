// The Dioxus Routable derive emits an unreachable-code warning for the catch-all route.
#![allow(unreachable_code)]

use dioxus::prelude::*;

use crate::api::types::FsEntry;
use crate::api::{provide_api_client, use_api_client, HealthResponse, UpdateCheckResponse};
use crate::components::music_player::provide_music_player_state;
use crate::components::shell::AppShell;
use crate::components::toast::provide_toast_state;
use crate::components::update_modal::{
    now_epoch_ms, read_local_pref, should_auto_check_update, stamp_last_check,
    UPDATE_SKIPPED_VERSION_KEY,
};
use crate::pages::{
    About, CleanUp, Compress, Convert, Converted, Files, Home, LostAtSeaView, Media, MoviePartyView, NotFound,
    PdfStudio, Settings, TransferView, Trash, Tutorial, Vault, WatchStream,
};

const CSS_BASE: Asset = asset!("/assets/styles/01-base.css");
const CSS_MEDIA: Asset = asset!("/assets/styles/02-media.css");
const CSS_MEDIA_VIEWER: Asset = asset!("/assets/styles/02b-media-viewer.css");
const CSS_STUDIO: Asset = asset!("/assets/styles/03-studio.css");
const CSS_FILES: Asset = asset!("/assets/styles/04-files.css");
const CSS_OVERRIDES: Asset = asset!("/assets/styles/05-overrides.css");
const ANIME_JS: Asset = asset!("/assets/anime.min.js");
const MOTION_JS: Asset = asset!("/assets/motion.js");
const PLAYER_ENGINE_JS: Asset = asset!("/assets/player_engine.js");
const MUSIC_ENGINE_JS: Asset = asset!("/assets/music_engine.js");
const PDFJS_JS: Asset = asset!("/assets/pdfjs/pdf.min.js");
const PDFJS_WORKER_JS: Asset = asset!("/assets/pdfjs/pdf.worker.min.js");
const PDF_VIEWER_JS: Asset = asset!("/assets/pdf_viewer.js");
const INTER_WOFF2: Asset = asset!("/assets/fonts/inter-latin.woff2");
const JAKARTA_WOFF2: Asset = asset!("/assets/fonts/plus-jakarta-sans-latin.woff2");
const ROBOTO_MEDIUM_WOFF2: Asset = asset!("/assets/fonts/roboto-medium-latin.woff2");

// Web uses same-origin (FastAPI or dx serve proxy); native desktop calls FastAPI directly.
#[cfg(target_arch = "wasm32")]
const API_BASE_URL: &str = "";
#[cfg(not(target_arch = "wasm32"))]
const API_BASE_URL: &str = "http://127.0.0.1:8000";

#[derive(Clone, Copy)]
pub struct ThemeState {
    pub mode: Signal<String>,
}

#[derive(Clone, Copy)]
pub struct BackendHealthState {
    pub health: Signal<Option<Result<HealthResponse, String>>>,
}

#[derive(Clone, Copy)]
pub struct SetupWizardState {
    pub open: Signal<bool>,
}

#[derive(Clone, Copy)]
pub struct UpdateState {
    pub available: Signal<Option<UpdateCheckResponse>>,
    pub open: Signal<bool>,
}

#[derive(Clone, Default, PartialEq)]
pub struct PendingHandoff {
    pub media_filename: Option<String>,
    pub open_media_manager: bool,
    pub open_local_item_id: Option<String>,
    pub media_category: Option<String>,
    pub fs_search_query: Option<String>,
    pub vault_note_title: Option<String>,
    pub vault_note_body: Option<String>,
    pub vault_open_path: Option<String>,
    pub compress_paths: Option<Vec<String>>,
}

#[derive(Clone, Default, PartialEq)]
pub struct HomeStatsCache {
    pub media_total: usize,
    pub note_total: usize,
    pub storage_total: u64,
    pub storage_free: u64,
    pub storage_used: u64,
    pub storage_root_label: String,
    pub workspace_root: String,
    pub video_count: usize,
    pub video_bytes: u64,
    pub audio_count: usize,
    pub audio_bytes: u64,
    pub image_count: usize,
    pub image_bytes: u64,
    pub document_count: usize,
    pub document_bytes: u64,
    pub converted_count: usize,
    pub converted_bytes: u64,
}

#[derive(Clone, Copy)]
pub struct HomeStatsState {
    pub cache: Signal<HomeStatsCache>,
}

#[derive(Clone, Default, PartialEq)]
pub struct DocsCache {
    pub items: Vec<FsEntry>,
    pub loaded: bool,
}

#[derive(Clone, Copy)]
pub struct DocsCacheState {
    pub cache: Signal<DocsCache>,
}

#[derive(Clone, Copy)]
pub struct HandoffState {
    pub pending: Signal<PendingHandoff>,
}

#[derive(Clone, Debug, PartialEq, Routable)]
pub enum Route {
    #[layout(AppShell)]
    #[route("/")]
    Home {},
    #[route("/media")]
    Media {},
    #[route("/files")]
    Files {},
    #[route("/convert")]
    Convert {},
    #[route("/converted")]
    Converted {},
    #[route("/pdf-studio")]
    PdfStudio {},
    #[route("/vault")]
    Vault {},
    #[route("/cleaner")]
    CleanUp {},
    #[route("/compress")]
    Compress {},
    #[route("/tutorial")]
    Tutorial {},
    #[route("/about")]
    About {},
    #[route("/trash")]
    Trash {},
    #[route("/settings")]
    Settings {},
    #[end_layout]
    #[route("/watch/:filename")]
    WatchStream { filename: String },
    #[route("/party/:party_id")]
    MoviePartyView { party_id: String },
    #[route("/transfer/:session_id")]
    TransferView { session_id: String },
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}

fn get_initial_theme() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(Some(val)) = storage.get_item("theme") {
                if val == "flux" {
                    return "dark".to_string();
                }
                if val == "dark" || val == "glass" || val == "light" {
                    return val;
                }
            }
        }
        let is_dark = web_sys::window()
            .and_then(|w| w.match_media("(prefers-color-scheme: dark)").ok())
            .flatten()
            .map(|m| m.matches())
            .unwrap_or(false);
        return if is_dark { "dark" } else { "light" }.to_string();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        "light".to_string()
    }
}

fn apply_theme_to_dom(theme_val: &str) {
    let val = match theme_val {
        "dark" | "glass" => theme_val,
        "flux" => "dark",
        _ => "light",
    };
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(document) = web_sys::window().and_then(|w| w.document()) {
            if let Some(doc_element) = document.document_element() {
                doc_element.set_attribute("data-theme", val).ok();
            }
        }
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            storage.set_item("theme", val).ok();
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = val;
    }
}

#[component]
pub fn App() -> Element {
    let mode = use_signal(get_initial_theme);
    use_context_provider(|| ThemeState { mode });
    provide_api_client(API_BASE_URL.to_string());
    provide_toast_state();
    provide_music_player_state();

    let mut health_sig = use_signal(|| None::<Result<HealthResponse, String>>);
    use_context_provider(|| BackendHealthState { health: health_sig });

    let mut wizard_open = use_signal(|| false);
    use_context_provider(|| SetupWizardState { open: wizard_open });

    let mut update_available = use_signal(|| None::<UpdateCheckResponse>);
    let mut update_open = use_signal(|| false);
    use_context_provider(|| UpdateState {
        available: update_available,
        open: update_open,
    });

    let handoff_pending = use_signal(PendingHandoff::default);
    use_context_provider(|| HandoffState {
        pending: handoff_pending,
    });

    let home_stats_cache = use_signal(HomeStatsCache::default);
    use_context_provider(|| HomeStatsState {
        cache: home_stats_cache,
    });

    let docs_cache = use_signal(DocsCache::default);
    use_context_provider(|| DocsCacheState {
        cache: docs_cache,
    });

    let api = use_api_client();
    let api_update = api.clone();
    use_effect(move || {
        let api = api_update.clone();
        spawn(async move {
            let _ = document::eval("new Promise(r => setTimeout(r, 3000))").await;
            let now_ms = now_epoch_ms();
            if !should_auto_check_update(now_ms) {
                return;
            }
            if let Ok(res) = api.check_update().await {
                if res.checked_ok {
                    stamp_last_check(now_ms);
                    let skipped = read_local_pref(UPDATE_SKIPPED_VERSION_KEY).unwrap_or_default();
                    if res.update_available && res.latest_version != skipped {
                        update_available.set(Some(res));
                        update_open.set(true);
                    }
                }
            }
        });
    });

    use_effect(move || {
        let api = api.clone();
        spawn(async move {
            let mut first = api.health().await;
            if first.is_err() {
                let _ = document::eval("new Promise(r => setTimeout(r, 500))").await;
                first = api.health().await;
            }
            let mut is_ok = first.is_ok();
            if let Ok(ref h) = first {
                if !h.storage.setup_completed {
                    wizard_open.set(true);
                }
            }
            health_sig.set(Some(first));

            if !is_ok {
                for _ in 0..8 {
                    let _ = document::eval("new Promise(r => setTimeout(r, 1500))").await;
                    let retry = api.health().await;
                    is_ok = retry.is_ok();
                    if let Ok(ref h) = retry {
                        if !h.storage.setup_completed {
                            wizard_open.set(true);
                        }
                    }
                    health_sig.set(Some(retry));
                    if is_ok {
                        break;
                    }
                }
            }

            // Periodic heartbeat detects if the server goes down or comes back mid-session.
            loop {
                let _ = document::eval("new Promise(r => setTimeout(r, 12000))").await;
                let probe = api.health().await;
                let probe_ok = probe.is_ok();
                let was_ok = matches!(health_sig.peek().as_ref(), Some(Ok(_)));
                if probe_ok != was_ok || health_sig.peek().is_none() {
                    if let Ok(ref h) = probe {
                        if !h.storage.setup_completed {
                            wizard_open.set(true);
                        }
                    }
                    health_sig.set(Some(probe));
                }
            }
        });
    });

    use_effect(move || {
        apply_theme_to_dom(&mode.read());
    });

    // Remove boot splash once Dioxus mounts, and tell Android WebView host to fade out native splash.
    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                "(function(){ \
                    var s = document.getElementById('fma-boot-splash'); \
                    if (s) s.remove(); \
                    var bg = document.getElementById('fma-boot-bg'); \
                    if (bg) bg.remove(); \
                    if (!window.FastMojoNative) return; \
                    if (window.__fmaReadySent) return; \
                    const notify = () => { \
                        if (window.__fmaReadySent) return; \
                        window.__fmaReadySent = true; \
                        requestAnimationFrame(() => requestAnimationFrame(() => { \
                            try { window.FastMojoNative.postMessage(JSON.stringify({ type: 'app_ready' })); } catch (_) {} \
                        })); \
                    }; \
                    const links = Array.from(document.querySelectorAll('link[rel=\"stylesheet\"]')); \
                    const pending = links.filter((l) => !l.sheet); \
                    if (pending.length === 0) { notify(); return; } \
                    let left = pending.length; \
                    const done = () => { if (--left <= 0) notify(); }; \
                    pending.forEach((l) => { \
                        l.addEventListener('load', done, { once: true }); \
                        l.addEventListener('error', done, { once: true }); \
                    }); \
                    setTimeout(notify, 2000); \
                })();",
            );
        });
    });

    // Inject __fma_get_back_target() so Android can ask the frontend for the
    // proper back-destination instead of relying on WebView history.
    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                "(function(){ \
                    window.__fma_get_back_target = function() { \
                        if (document.querySelector('.fs-quicklook-backdrop, .fma-del-backdrop, .fma-upcoming-backdrop, .fs-plus-backdrop, .media-sel-more-backdrop, .gv-overlay')) return null; \
                        var r = document.getElementById('fs-explorer-root'); \
                        if (r && r.getAttribute('data-can-handle-back') === '1') return null; \
                        var cur = window.location && window.location.pathname ? window.location.pathname : '/'; \
                        if (cur === '/' || cur === '') return null; \
                        return '/'; \
                    }; \
                })()",
            );
        });
    });

    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                "if ('serviceWorker' in navigator) { navigator.serviceWorker.register('/sw.js').catch(() => {}); }",
            );
        });
    });

    /* Universal floating page-number fast-scroll thumb for all document viewers */
    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                r##"
                (function() {
                    if (window.__fmaDocScrubberInstalled) return;
                    window.__fmaDocScrubberInstalled = true;
                    const SELECTOR = '.acrobat-page-scroll, .acrobat-canvas, .pdfcraft-canvas, .fs-quicklook-body, .gdoc-body, .office-preview-body';
                    let activeEl = null;
                    let dragging = false;

                    const wrap = document.createElement('div');
                    wrap.className = 'fma-doc-scrubber';
                    wrap.style.display = 'none';
                    const badge = document.createElement('span');
                    badge.className = 'fma-doc-scrub-badge';
                    badge.textContent = '1/1';
                    const thumb = document.createElement('button');
                    thumb.type = 'button';
                    thumb.className = 'fma-doc-scrub-thumb';
                    thumb.setAttribute('aria-label', 'Scroll document pages');
                    thumb.innerHTML = '&#x2195;';
                    wrap.appendChild(badge);
                    wrap.appendChild(thumb);
                    document.body.appendChild(wrap);

                    function pickActiveContainer() {
                        const els = document.querySelectorAll(SELECTOR);
                        let best = null;
                        for (let i = 0; i < els.length; i++) {
                            const el = els[i];
                            const r = el.getBoundingClientRect();
                            if (r.width > 120 && r.height > 120 && el.scrollHeight > el.clientHeight + 80) {
                                best = el;
                            }
                        }
                        return best;
                    }

                    function update() {
                        const el = pickActiveContainer();
                        if (!el) {
                            wrap.style.display = 'none';
                            activeEl = null;
                            return;
                        }
                        activeEl = el;
                        const rect = el.getBoundingClientRect();
                        const maxScroll = Math.max(1, el.scrollHeight - el.clientHeight);
                        const ratio = Math.max(0, Math.min(1, el.scrollTop / maxScroll));
                        const topPad = rect.top + 16;
                        const trackH = Math.max(40, rect.height - 76);
                        wrap.style.display = 'flex';
                        wrap.style.top = (topPad + ratio * trackH) + 'px';
                        wrap.style.right = Math.max(6, window.innerWidth - rect.right + 6) + 'px';

                        const pageSheets = el.querySelectorAll('.acrobat-page-sheet, .fs-quicklook-pdf-page, .office-slide-card, .fs-office-slide, .gdoc-page');
                        let total = pageSheets.length;
                        let cur = 1;
                        if (total > 1) {
                            const midY = rect.top + rect.height * 0.35;
                            for (let k = 0; k < pageSheets.length; k++) {
                                const pr = pageSheets[k].getBoundingClientRect();
                                if (pr.top <= midY) cur = k + 1;
                            }
                        } else {
                            total = Math.max(1, Math.ceil(el.scrollHeight / Math.max(1, el.clientHeight)));
                            cur = Math.min(total, Math.max(1, Math.round(ratio * (total - 1)) + 1));
                        }
                        badge.textContent = cur + '/' + total;
                    }

                    function scrollToPointer(clientY) {
                        if (!activeEl) return;
                        const rect = activeEl.getBoundingClientRect();
                        const topPad = rect.top + 16;
                        const trackH = Math.max(40, rect.height - 76);
                        const ratio = Math.max(0, Math.min(1, (clientY - topPad) / trackH));
                        const maxScroll = Math.max(0, activeEl.scrollHeight - activeEl.clientHeight);
                        activeEl.scrollTop = ratio * maxScroll;
                        update();
                    }

                    thumb.addEventListener('pointerdown', function(e) {
                        dragging = true;
                        wrap.classList.add('is-dragging');
                        try { thumb.setPointerCapture(e.pointerId); } catch (_) {}
                        e.preventDefault();
                        e.stopPropagation();
                    });
                    window.addEventListener('pointermove', function(e) {
                        if (!dragging) return;
                        scrollToPointer(e.clientY);
                    });
                    window.addEventListener('pointerup', function() {
                        if (!dragging) return;
                        dragging = false;
                        wrap.classList.remove('is-dragging');
                    });

                    document.addEventListener('scroll', function() { update(); }, true);
                    window.addEventListener('resize', update);
                    const mo = new MutationObserver(function() { update(); });
                    if (document.body) mo.observe(document.body, { childList: true, subtree: true });
                    setInterval(update, 600);
                })();
                "##,
            );
        });
    });

    let font_face_css = format!(
        "@font-face {{ font-family: 'Inter'; src: url('{INTER_WOFF2}') format('woff2'); font-weight: 100 900; font-style: normal; font-display: swap; }} \
         @font-face {{ font-family: 'Plus Jakarta Sans'; src: url('{JAKARTA_WOFF2}') format('woff2'); font-weight: 200 800; font-style: normal; font-display: swap; }} \
         @font-face {{ font-family: 'Roboto Medium'; src: url('{ROBOTO_MEDIUM_WOFF2}') format('woff2'); font-weight: 400 800; font-style: normal; font-display: swap; }}"
    );

    let pdf_worker_boot_js = format!("window.__fmaPdfWorkerUrl = '{PDFJS_WORKER_JS}';");

    rsx! {
        document::Link { rel: "preload", r#as: "font", r#type: "font/woff2", crossorigin: "anonymous", href: INTER_WOFF2 }
        document::Link { rel: "preload", r#as: "font", r#type: "font/woff2", crossorigin: "anonymous", href: JAKARTA_WOFF2 }
        document::Link { rel: "preload", r#as: "font", r#type: "font/woff2", crossorigin: "anonymous", href: ROBOTO_MEDIUM_WOFF2 }
        document::Link { rel: "stylesheet", href: CSS_BASE }
        document::Link { rel: "stylesheet", href: CSS_MEDIA }
        document::Link { rel: "stylesheet", href: CSS_MEDIA_VIEWER }
        document::Link { rel: "stylesheet", href: CSS_STUDIO }
        document::Link { rel: "stylesheet", href: CSS_FILES }
        document::Link { rel: "stylesheet", href: CSS_OVERRIDES }
        style { "{font_face_css}" }
        script { "{pdf_worker_boot_js}" }
        document::Script { src: ANIME_JS }
        document::Script { src: MOTION_JS }
        document::Script { src: PLAYER_ENGINE_JS }
        document::Script { src: MUSIC_ENGINE_JS }
        document::Script { src: PDFJS_JS }
        document::Script { src: PDF_VIEWER_JS }
        ErrorBoundary {
            handle_error: move |errors: ErrorContext| {
                rsx! {
                    LostAtSeaView {
                        is_fullscreen: true,
                        digits: "404".to_string(),
                        heading_tag: "Lost at Sea".to_string(),
                        subtitle: "FastMojoApp hit an unexpected error — give it a shake or reload to sail smoothly again.".to_string(),
                        cta_label: "Reload App".to_string(),
                        on_cta: move |_| {
                            errors.clear_errors();
                            let _ = document::eval("window.location.href = '/';");
                        },
                    }
                }
            },
            Router::<Route> {}
        }
    }
}
