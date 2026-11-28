use dioxus::prelude::*;

const LOGO_ASSET: Asset = asset!("/assets/logo.jpeg");

#[component]
pub fn Logo(compact: bool) -> Element {
    if compact {
        rsx! {
            div {
                class: "brand-logo-wrap",
                role: "img",
                aria_label: "FastMojoApp logo",
                img {
                    class: "brand-logo-img",
                    src: LOGO_ASSET,
                    alt: "FastMojoApp Logo",
                }
            }
        }
    } else {
        rsx! {
            div {
                class: "hero-logo-showcase",
                role: "img",
                aria_label: "FastMojoApp emblem",
                div { class: "hero-logo-glow" }
                div { class: "hero-logo-frame",
                    img {
                        class: "hero-logo-img",
                        src: LOGO_ASSET,
                        alt: "FastMojoApp Logo",
                    }
                    div { class: "hero-logo-gloss" }
                }
                div { class: "hero-logo-reflection" }
            }
        }
    }
}
