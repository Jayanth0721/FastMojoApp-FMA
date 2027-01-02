use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::{BackendHealthState, Route};

#[cfg(target_arch = "wasm32")]
#[cfg(target_arch = "wasm32")]
#[path = "not_found_sim.rs"]
mod sim;

#[cfg(not(target_arch = "wasm32"))]
mod sim {
    use dioxus::prelude::{Signal, WritableExt};

    #[derive(Clone)]
    pub struct EngineHandle;

    impl EngineHandle {
        pub fn mount(_digits: [String; 3]) -> Option<Self> {
            None
        }
        pub fn set_winter(&self, _on: bool) {}
        pub fn set_sound(&self, _on: bool) {}
        pub fn shake(&self) {}
        pub fn reset_ice(&self) {}
        pub fn pointer_down(&self, _x: f64, _y: f64) {}
        pub fn pointer_move(&self, _x: f64, _y: f64, _held: bool) {}
        pub fn pointer_up(&self) {}
        pub fn set_digits(&self, _digits: [String; 3]) {}
        pub fn destroy(&self) {}
    }

    pub fn request_motion_permission(mut tilt_label: Signal<String>) {
        tilt_label.set("Tilt Ready".to_string());
    }
}

fn parse_three_digits(raw: &str) -> [String; 3] {
    let mut chars = raw
        .chars()
        .take(3)
        .map(|c| c.to_string())
        .collect::<Vec<_>>();
    while chars.len() < 3 {
        chars.push("4".to_string());
    }
    [chars.remove(0), chars.remove(0), chars.remove(0)]
}

#[component]
pub fn LostAtSeaView(
    #[props(default = "404".to_string())] digits: String,
    #[props(default = "Lost at Sea".to_string())] heading_tag: String,
    #[props(default = String::new())] path_hint: String,
    #[props(default = "The page drifted away. Give it a shake and bring it back to shore.".to_string())]
    subtitle: String,
    #[props(default = "Take me home".to_string())] cta_label: String,
    on_cta: Callback<()>,
    #[props(default)] secondary_label: Option<String>,
    #[props(default)] on_secondary: Option<Callback<()>>,
    #[props(default = false)] is_fullscreen: bool,
) -> Element {
    let mut winter = use_signal(|| false);
    let mut sound_on = use_signal(|| false);
    let tilt_label = use_signal(|| "Enable Tilt".to_string());

    let engine_slot = use_hook(|| Rc::new(RefCell::new(None::<sim::EngineHandle>)));
    let slot_mount = engine_slot.clone();
    let slot_digits = engine_slot.clone();
    let slot_drop = engine_slot.clone();
    let initial_digits = parse_three_digits(&digits);

    use_effect(move || {
        if slot_mount.borrow().is_none() {
            *slot_mount.borrow_mut() = sim::EngineHandle::mount(initial_digits.clone());
        }
    });

    use_effect(use_reactive(&digits, move |next_digits| {
        if let Some(ref eng) = *slot_digits.borrow() {
            eng.set_digits(parse_three_digits(&next_digits));
        }
    }));

    use_drop(move || {
        if let Some(handle) = slot_drop.borrow_mut().take() {
            handle.destroy();
        }
    });

    let slot_down = engine_slot.clone();
    let slot_move = engine_slot.clone();
    let slot_up = engine_slot.clone();
    let slot_cancel = engine_slot.clone();
    let slot_leave = engine_slot.clone();
    let slot_winter = engine_slot.clone();
    let slot_shake = engine_slot.clone();
    let slot_reset = engine_slot.clone();
    let slot_sound = engine_slot.clone();

    let page_cls = if is_fullscreen {
        "lost-sea-page is-fullscreen"
    } else {
        "lost-sea-page"
    };

    rsx! {
        div { class: "{page_cls}",
            canvas {
                id: "lost-sea-canvas",
                class: "lost-sea-canvas",
                onpointerdown: move |e| {
                    let coords = e.element_coordinates();
                    if let Some(ref eng) = *slot_down.borrow() {
                        eng.pointer_down(coords.x, coords.y);
                    }
                },
                onpointermove: move |e| {
                    let coords = e.element_coordinates();
                    let held = !e.held_buttons().is_empty();
                    if let Some(ref eng) = *slot_move.borrow() {
                        eng.pointer_move(coords.x, coords.y, held);
                    }
                },
                onpointerup: move |_| {
                    if let Some(ref eng) = *slot_up.borrow() {
                        eng.pointer_up();
                    }
                },
                onpointercancel: move |_| {
                    if let Some(ref eng) = *slot_cancel.borrow() {
                        eng.pointer_up();
                    }
                },
                onpointerleave: move |_| {
                    if let Some(ref eng) = *slot_leave.borrow() {
                        eng.pointer_up();
                    }
                },
            }

            div {
                id: "lost-sea-frost-overlay",
                class: "lost-sea-frost-overlay",
            }

            div { class: "lost-sea-brand-mark",
                "FastMojoApp"
            }

            header { class: "lost-sea-brand",
                h1 { class: "lost-sea-brand-title", "{heading_tag}" }
                p { class: "lost-sea-brand-sub",
                    if !path_hint.is_empty() {
                        code { "{path_hint}" }
                        " — "
                    }
                    "{subtitle}"
                }
            }

            div {
                id: "lost-sea-ice-status",
                class: "lost-sea-ice-status",
                "data-visible": "false",
            }

            a {
                id: "lost-sea-home-buoy",
                class: "lost-sea-home-buoy",
                href: "/",
                onclick: move |e| {
                    e.prevent_default();
                    on_cta.call(());
                },
                "{cta_label}"
            }

            div { class: "lost-sea-control-pill",
                if let (Some(sec_lbl), Some(sec_cb)) = (secondary_label.clone(), on_secondary) {
                    button {
                        class: "lost-sea-pill-btn",
                        onclick: move |_| sec_cb.call(()),
                        "{sec_lbl}"
                    }
                }
                button {
                    class: if winter() { "lost-sea-pill-btn is-active" } else { "lost-sea-pill-btn" },
                    onclick: move |_| {
                        let next = !winter();
                        winter.set(next);
                        if let Some(ref eng) = *slot_winter.borrow() {
                            eng.set_winter(next);
                        }
                    },
                    if winter() { "Winter: On" } else { "Winter Edition" }
                }
                if winter() {
                    button {
                        class: "lost-sea-pill-btn",
                        onclick: move |_| {
                            if let Some(ref eng) = *slot_reset.borrow() {
                                eng.reset_ice();
                            }
                        },
                        "Reset Ice"
                    }
                }
                button {
                    class: "lost-sea-pill-btn",
                    onclick: move |_| {
                        if let Some(ref eng) = *slot_shake.borrow() {
                            eng.shake();
                        }
                    },
                    "Shake"
                }
                button {
                    class: "lost-sea-pill-btn",
                    onclick: move |_| {
                        sim::request_motion_permission(tilt_label);
                    },
                    "{tilt_label}"
                }
                button {
                    class: if sound_on() { "lost-sea-pill-btn is-active" } else { "lost-sea-pill-btn" },
                    onclick: move |_| {
                        let next = !sound_on();
                        sound_on.set(next);
                        if let Some(ref eng) = *slot_sound.borrow() {
                            eng.set_sound(next);
                        }
                    },
                    if sound_on() { "Sound: On" } else { "Sound" }
                }
            }
        }
    }
}

#[component]
pub fn NotFound(segments: Vec<String>) -> Element {
    let nav = use_navigator();
    let api = use_api_client();
    let mut health_state = use_context::<BackendHealthState>();
    let bad_path = if segments.is_empty() {
        "/404".to_string()
    } else {
        format!("/{}", segments.join("/"))
    };
    let is_offline = matches!(health_state.health.read().as_ref(), Some(Err(_)));

    if is_offline {
        rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                path_hint: bad_path,
                subtitle: "The FastMojoApp server isn't responding right now. Give it a shake or retry connecting.".to_string(),
                cta_label: "Retry Connection".to_string(),
                on_cta: move |_| {
                    let api = api.clone();
                    spawn(async move {
                        let res = api.health().await;
                        health_state.health.set(Some(res));
                    });
                },
                secondary_label: Some("Settings".to_string()),
                on_secondary: move |_| {
                    nav.push(Route::Settings {});
                },
            }
        }
    } else {
        rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                path_hint: bad_path,
                subtitle: "The page drifted away. Give it a shake and bring it back to shore.".to_string(),
                cta_label: "Take me home".to_string(),
                on_cta: move |_| {
                    nav.push(Route::Home {});
                },
            }
        }
    }
}
