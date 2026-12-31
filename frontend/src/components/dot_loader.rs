use dioxus::prelude::*;

/// Picks a random loader index in `0..4` on mount:
/// 0 = dotted sphere, 1 = dotted infinity, 2 = dotted petal comet, 3 = dotted isometric cube.
fn pick_random_variant() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Math::random() * 4.0).floor() as usize % 4
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(0);
        nanos % 4
    }
}

/// Minimal monochrome dotted geometric loader inspired by ExpoKit.
/// Randomly chooses one of 4 animated SVG symbols each time it mounts.
#[component]
pub fn DotLoader(
    #[props(default = 56)] size: u32,
    #[props(default = String::new())] label: String,
) -> Element {
    let variant = use_signal(pick_random_variant);
    let v = *variant.read();

    rsx! {
        div { class: "fma-dot-loader", role: "status", aria_label: if label.is_empty() { "Loading" } else { "{label}" },
            svg {
                class: "fma-dot-loader-svg",
                width: "{size}",
                height: "{size}",
                view_box: "0 0 80 80",
                fill: "currentColor",
                "aria-hidden": "true",
                match v {
                    0 => rsx! {
                        // 1. Dotted Sphere
                        g { class: "fma-dl-sphere",
                            for (i, (x, y, r)) in SPHERE_DOTS.iter().enumerate() {
                                circle {
                                    key: "sp-{i}",
                                    class: "fma-dl-dot",
                                    cx: "{x}",
                                    cy: "{y}",
                                    r: "{r}",
                                    style: "animation-delay: {(i % 12) as f32 * 0.11:.2}s;",
                                }
                            }
                        }
                    },
                    1 => rsx! {
                        // 2. Dotted Infinity (∞)
                        g { class: "fma-dl-inf",
                            for (i, (x, y)) in INFINITY_DOTS.iter().enumerate() {
                                circle {
                                    key: "inf-{i}",
                                    class: "fma-dl-dot fma-dl-wave",
                                    cx: "{x}",
                                    cy: "{y}",
                                    r: "2.1",
                                    style: "animation-delay: {i as f32 * 0.065:.3}s;",
                                }
                            }
                        }
                    },
                    2 => rsx! {
                        // 3. Dotted 5-Petal Star / Comet
                        g { class: "fma-dl-star",
                            for (i, (x, y)) in PETAL_DOTS.iter().enumerate() {
                                circle {
                                    key: "pt-{i}",
                                    class: "fma-dl-dot fma-dl-comet",
                                    cx: "{x}",
                                    cy: "{y}",
                                    r: "1.9",
                                    style: "animation-delay: {i as f32 * 0.055:.3}s;",
                                }
                            }
                        }
                    },
                    _ => rsx! {
                        // 4. Dotted Isometric Cube
                        g { class: "fma-dl-cube",
                            for (i, (x, y)) in CUBE_DOTS.iter().enumerate() {
                                circle {
                                    key: "cb-{i}",
                                    class: "fma-dl-dot fma-dl-pulse",
                                    cx: "{x}",
                                    cy: "{y}",
                                    r: "1.85",
                                    style: "animation-delay: {(i % 9) as f32 * 0.11:.2}s;",
                                }
                            }
                        }
                    },
                }
            }
            if !label.is_empty() {
                span { class: "fma-dot-loader-label", "{label}" }
            }
        }
    }
}

const SPHERE_DOTS: &[(f32, f32, f32)] = &[
    (40.0, 13.0, 1.9), (51.0, 15.5, 1.7), (29.0, 15.5, 1.7),
    (60.0, 22.0, 1.8), (45.0, 21.0, 2.2), (34.0, 21.5, 1.6), (20.0, 22.0, 1.8),
    (65.0, 32.0, 1.8), (54.0, 29.0, 2.3), (40.0, 30.0, 1.9), (26.0, 31.0, 2.1), (15.0, 32.0, 1.7),
    (67.0, 42.0, 1.9), (58.0, 40.0, 1.6), (47.0, 41.0, 2.4), (33.0, 42.0, 1.7), (22.0, 40.0, 2.2), (13.0, 42.0, 1.8),
    (63.0, 52.0, 1.7), (52.0, 51.0, 2.0), (40.0, 52.0, 2.2), (28.0, 50.0, 1.8), (17.0, 52.0, 1.7),
    (56.0, 61.0, 1.8), (45.0, 61.0, 1.6), (34.0, 61.0, 1.9), (24.0, 60.0, 1.6),
    (40.0, 67.0, 1.9),
];

const INFINITY_DOTS: &[(f32, f32)] = &[
    (40.0, 40.0), (46.0, 33.0), (54.0, 28.0), (62.0, 29.0), (67.0, 34.0), (68.0, 40.0),
    (67.0, 46.0), (62.0, 51.0), (54.0, 52.0), (46.0, 47.0), (40.0, 40.0),
    (34.0, 33.0), (26.0, 28.0), (18.0, 29.0), (13.0, 34.0), (12.0, 40.0),
    (13.0, 46.0), (18.0, 51.0), (26.0, 52.0), (34.0, 47.0),
];

const PETAL_DOTS: &[(f32, f32)] = &[
    // Top petal
    (40.0, 14.0), (44.0, 19.0), (44.0, 26.0), (42.0, 31.0),
    // Upper-right petal
    (51.0, 29.0), (59.0, 29.0), (64.0, 34.0), (61.0, 40.0), (54.0, 41.0),
    // Lower-right petal
    (56.0, 49.0), (58.0, 57.0), (53.0, 63.0), (46.0, 60.0), (42.0, 53.0),
    // Lower-left petal
    (37.0, 54.0), (33.0, 61.0), (26.0, 63.0), (22.0, 57.0), (24.0, 49.0),
    // Upper-left petal
    (25.0, 41.0), (19.0, 40.0), (16.0, 34.0), (21.0, 29.0), (29.0, 29.0),
    // Back to top
    (36.0, 26.0), (36.0, 19.0),
];

const CUBE_DOTS: &[(f32, f32)] = &[
    // Outer hexagon edges
    (40.0, 14.0), (47.0, 18.0), (54.0, 22.0), (61.0, 26.0),
    (61.0, 33.0), (61.0, 40.0), (61.0, 47.0), (61.0, 54.0),
    (54.0, 58.0), (47.0, 62.0), (40.0, 66.0),
    (33.0, 62.0), (26.0, 58.0), (19.0, 54.0),
    (19.0, 47.0), (19.0, 40.0), (19.0, 33.0), (19.0, 26.0),
    (26.0, 22.0), (33.0, 18.0),
    // Inner Y spokes
    (40.0, 22.0), (40.0, 30.0), (40.0, 38.0), (40.0, 46.0), (40.0, 54.0),
    (26.0, 30.0), (33.0, 34.0),
    (54.0, 30.0), (47.0, 34.0),
];
