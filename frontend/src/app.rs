use dioxus::prelude::*;

use crate::api::{provide_api_client, use_api_client, HealthResponse};
use crate::components::shell::AppShell;
use crate::components::toast::provide_toast_state;
use crate::pages::{Convert, Home, Media, NotFound, Settings, Tutorial, Vault};

const APP_CSS: Asset = asset!("/assets/app.css");
const ANIME_JS: Asset = asset!("/assets/anime.min.js");
const MOTION_JS: Asset = asset!("/assets/motion.js");
const INTER_WOFF2: Asset = asset!("/assets/fonts/inter-latin.woff2");
const JAKARTA_WOFF2: Asset = asset!("/assets/fonts/plus-jakarta-sans-latin.woff2");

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

#[derive(Clone, Default, PartialEq)]
pub struct PendingHandoff {
    pub media_filename: Option<String>,
    pub vault_note_title: Option<String>,
    pub vault_note_body: Option<String>,
    pub vault_open_path: Option<String>,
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
    #[route("/convert")]
    Convert {},
    #[route("/vault")]
    Vault {},
    #[route("/tutorial")]
    Tutorial {},
    #[route("/settings")]
    Settings {},
    #[route("/:..segments")]
    NotFound { segments: Vec<String> },
}

fn get_initial_theme() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(Some(val)) = storage.get_item("theme") {
                if val == "dark" || val == "flux" || val == "light" {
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
        "dark" | "flux" => theme_val,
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

    let mut health_sig = use_signal(|| None::<Result<HealthResponse, String>>);
    use_context_provider(|| BackendHealthState { health: health_sig });

    let mut wizard_open = use_signal(|| false);
    use_context_provider(|| SetupWizardState { open: wizard_open });

    let handoff_pending = use_signal(PendingHandoff::default);
    use_context_provider(|| HandoffState {
        pending: handoff_pending,
    });

    let api = use_api_client();
    use_effect(move || {
        let api = api.clone();
        spawn(async move {
            let first = api.health().await;
            let mut is_ok = first.is_ok();
            if let Ok(ref h) = first {
                if !h.storage.setup_completed {
                    wizard_open.set(true);
                }
            }
            health_sig.set(Some(first));

            if !is_ok {
                for _ in 0..10 {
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
        });
    });

    use_effect(move || {
        apply_theme_to_dom(&mode.read());
    });

    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                "if ('serviceWorker' in navigator) { navigator.serviceWorker.register('/sw.js').catch(() => {}); }",
            );
        });
    });

    let font_face_css = format!(
        "@font-face {{ font-family: 'Inter'; src: url('{INTER_WOFF2}') format('woff2'); font-weight: 100 900; font-style: normal; font-display: swap; }} \
         @font-face {{ font-family: 'Plus Jakarta Sans'; src: url('{JAKARTA_WOFF2}') format('woff2'); font-weight: 200 800; font-style: normal; font-display: swap; }}"
    );

    rsx! {
        document::Link { rel: "preload", r#as: "font", r#type: "font/woff2", crossorigin: "anonymous", href: INTER_WOFF2 }
        document::Link { rel: "preload", r#as: "font", r#type: "font/woff2", crossorigin: "anonymous", href: JAKARTA_WOFF2 }
        document::Link { rel: "stylesheet", href: APP_CSS }
        style { "{font_face_css}" }
        document::Script { src: ANIME_JS }
        document::Script { src: MOTION_JS }
        Router::<Route> {}
    }
}
