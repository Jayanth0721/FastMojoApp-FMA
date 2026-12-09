use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::{BackendHealthState, Route};

#[cfg(target_arch = "wasm32")]
mod sim {
    use std::cell::RefCell;
    use std::f64::consts::{PI, TAU};
    use std::rc::Rc;

    use dioxus::prelude::{Signal, WritableExt};
    use js_sys::{Function, Promise, Reflect};
    use wasm_bindgen::prelude::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{
        AudioContext, CanvasRenderingContext2d, DeviceMotionEvent, DeviceOrientationEvent,
        Document, Element, Event, HtmlCanvasElement, HtmlElement, OscillatorType, Window,
    };

    const SPRING_COLS: usize = 104;
    const WATER_SURFACE_RATIO: f64 = 0.42; // Abyssal obsidian sky top 42%, sea-glass tank lower 58%
    const DT_MIN: f64 = 0.001;
    const DT_MAX: f64 = 0.033;

    type RafSlot = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

    /// Deterministic PRNG for procedural splashes, snow, web fractures, and rigid shards.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(if seed == 0 {
                0x9e37_79b9_7f4a_7c15
            } else {
                seed
            })
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn f64(&mut self) -> f64 {
            ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
        }

        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.f64()
        }
    }

    #[derive(Clone)]
    struct FloatBody {
        label: String,
        x: f64,
        y: f64,
        vx: f64,
        vy: f64,
        angle: f64,
        omega: f64,
        radius: f64,
        density: f64,
    }

    /// Buoyant underwater glass card drifting alongside the 4·0·4 blocks.
    struct DriftingCard {
        x: f64,
        y: f64,
        vx: f64,
        vy: f64,
        angle: f64,
        omega: f64,
        w: f64,
        h: f64,
        density: f64,
    }

    struct Bubble {
        x: f64,
        y: f64,
        r: f64,
        vy: f64,
        wobble: f64,
    }

    struct Droplet {
        x: f64,
        y: f64,
        vx: f64,
        vy: f64,
        r: f64,
        life: f64,
        icy: bool,
    }

    struct Snowflake {
        x: f64,
        y: f64,
        vy: f64,
        vx: f64,
        r: f64,
        alpha: f64,
    }

    #[derive(Clone, Copy)]
    enum FishKind {
        BlueTang,
        Clownfish,
        Chromis,
        Coral,
        GoldTang,
    }

    struct Fish {
        x: f64,
        y_frac: f64,
        dir: f64,
        speed: f64,
        scale: f64,
        phase: f64,
        kind: FishKind,
        flee_boost: f64,
    }

    struct Crab {
        x: f64,
        dir: f64,
        speed: f64,
        phase: f64,
        scurry: f64,
    }

    struct Pebble {
        x_frac: f64,
        rx: f64,
        ry: f64,
        shade: &'static str,
    }

    struct CrackSegment {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        threshold: f64,
        width: f64,
        is_viewport_frac: bool,
    }

    struct IceShard {
        x: f64,
        y: f64,
        vx: f64,
        vy: f64,
        angle: f64,
        omega: f64,
        pts: Vec<(f64, f64)>,
        melt: f64,
        density: f64,
    }

    /// Synthesizes water splash & crystalline ice crack tones cleanly without external audio files.
    struct AudioSynth {
        ctx: Option<AudioContext>,
        enabled: bool,
        last_splash_ms: f64,
        last_crack_ms: f64,
    }

    impl AudioSynth {
        fn new() -> Self {
            Self {
                ctx: None,
                enabled: false,
                last_splash_ms: 0.0,
                last_crack_ms: 0.0,
            }
        }

        fn ensure_ready(&mut self) {
            if !self.enabled {
                return;
            }
            if self.ctx.is_none() {
                if let Ok(ctx) = AudioContext::new() {
                    self.ctx = Some(ctx);
                }
            }
            if let Some(ref ctx) = self.ctx {
                let _ = ctx.resume();
            }
        }

        fn tone(&self, kind: OscillatorType, f0: f32, f1: f32, dur: f64, vol: f32) {
            let Some(ref ctx) = self.ctx else {
                return;
            };
            let now = ctx.current_time();
            let Ok(osc) = ctx.create_oscillator() else {
                return;
            };
            let Ok(gain) = ctx.create_gain() else {
                return;
            };
            osc.set_type(kind);
            let freq = osc.frequency();
            let _ = freq.set_value_at_time(f0.max(20.0), now);
            let _ = freq.exponential_ramp_to_value_at_time(f1.max(20.0), now + dur);

            let gp = gain.gain();
            let _ = gp.set_value_at_time(vol.max(0.001), now);
            let _ = gp.exponential_ramp_to_value_at_time(0.0005, now + dur);

            let dest = ctx.destination();
            if osc.connect_with_audio_node(&gain).is_ok()
                && gain.connect_with_audio_node(&dest).is_ok()
            {
                let _ = osc.start();
                let _ = osc.stop_with_when(now + dur + 0.02);
            }
        }

        fn play_splash(&mut self, intensity: f64, now_ms: f64) {
            if !self.enabled || now_ms - self.last_splash_ms < 85.0 {
                return;
            }
            self.last_splash_ms = now_ms;
            self.ensure_ready();
            let clamped = intensity.clamp(0.2, 1.5) as f32;
            self.tone(
                OscillatorType::Sine,
                210.0 + clamped * 150.0,
                82.0,
                0.20,
                0.048 * clamped,
            );
            self.tone(
                OscillatorType::Triangle,
                460.0 + clamped * 220.0,
                165.0,
                0.12,
                0.022 * clamped,
            );
        }

        fn play_crack(&mut self, shatter: bool, now_ms: f64) {
            if !self.enabled || (!shatter && now_ms - self.last_crack_ms < 95.0) {
                return;
            }
            self.last_crack_ms = now_ms;
            self.ensure_ready();
            if shatter {
                self.tone(OscillatorType::Triangle, 1480.0, 240.0, 0.30, 0.09);
                self.tone(OscillatorType::Sine, 2120.0, 410.0, 0.24, 0.065);
                self.tone(OscillatorType::Triangle, 660.0, 130.0, 0.36, 0.075);
            } else {
                self.tone(OscillatorType::Triangle, 1240.0, 510.0, 0.095, 0.048);
            }
        }
    }

    pub struct SeaEngine {
        window: Window,
        canvas: HtmlCanvasElement,
        ctx: CanvasRenderingContext2d,
        buoy_el: Option<HtmlElement>,
        frost_el: Option<HtmlElement>,
        status_el: Option<Element>,

        width: f64,
        height: f64,
        dpr: f64,
        time: f64,
        last_ts_ms: f64,
        last_status_text: String,

        // Desktop window screenX/screenY motion tracking
        last_screen_x: f64,
        last_screen_y: f64,
        last_win_vx: f64,
        last_win_vy: f64,
        win_frames_settled: u32,

        // Mobile tilt & motion jerk tracking
        target_tilt_x: f64,
        tilt_x: f64,
        last_acc_x: f64,
        last_acc_y: f64,
        has_acc_sample: bool,

        // 1D Hooke's-law water springs
        water_y: Vec<f64>,
        water_vy: Vec<f64>,

        // Interactive objects & marine life
        bodies: Vec<FloatBody>,
        card: DriftingCard,
        drag_idx: Option<usize>,
        drag_card: bool,
        pointer_x: f64,
        pointer_y: f64,
        pointer_active: bool,
        pointer_down_flag: bool,
        drag_vx: f64,
        drag_vy: f64,

        bubbles: Vec<Bubble>,
        droplets: Vec<Droplet>,
        snow: Vec<Snowflake>,
        fish: Vec<Fish>,
        crab: Crab,
        pebbles: Vec<Pebble>,

        // Winter frost, webbed fracture & rigid-body shard state
        winter: bool,
        freeze_alpha: f64,
        ice_stress: f64,
        shattered: bool,
        cracks: Vec<CrackSegment>,
        edge_cracks: Vec<CrackSegment>,
        shards: Vec<IceShard>,

        rng: Rng,
        audio: AudioSynth,

        // Owned RAF & window listeners cleaned up on Drop
        destroyed: bool,
        raf_id: Option<i32>,
        raf_slot: Option<RafSlot>,
        resize_cb: Option<Closure<dyn FnMut(Event)>>,
        motion_cb: Option<Closure<dyn FnMut(Event)>>,
        orient_cb: Option<Closure<dyn FnMut(Event)>>,
    }

    impl SeaEngine {
        fn new(
            window: Window,
            document: Document,
            canvas: HtmlCanvasElement,
            digits: [String; 3],
        ) -> Option<Self> {
            let ctx = canvas
                .get_context("2d")
                .ok()
                .flatten()?
                .dyn_into::<CanvasRenderingContext2d>()
                .ok()?;

            let buoy_el = document
                .get_element_by_id("lost-sea-home-buoy")
                .and_then(|el| el.dyn_into::<HtmlElement>().ok());
            let frost_el = document
                .get_element_by_id("lost-sea-frost-overlay")
                .and_then(|el| el.dyn_into::<HtmlElement>().ok());
            let status_el = document.get_element_by_id("lost-sea-ice-status");

            let mut rng = Rng::new((js_sys::Date::now() as u64) ^ 0x517c_c1b7_2722_0a95);

            let sx = window
                .screen_x()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let sy = window
                .screen_y()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);

            let bubbles = (0..32)
                .map(|_| Bubble {
                    x: rng.range(20.0, 1200.0),
                    y: rng.range(300.0, 760.0),
                    r: rng.range(1.6, 4.8),
                    vy: rng.range(18.0, 48.0),
                    wobble: rng.range(0.0, TAU),
                })
                .collect();

            let snow = (0..96)
                .map(|_| Snowflake {
                    x: rng.range(0.0, 1600.0),
                    y: rng.range(0.0, 820.0),
                    vy: rng.range(26.0, 68.0),
                    vx: rng.range(-18.0, 18.0),
                    r: rng.range(1.1, 3.6),
                    alpha: rng.range(0.35, 0.92),
                })
                .collect();

            let fish = vec![
                Fish {
                    x: 190.0,
                    y_frac: 0.62,
                    dir: 1.0,
                    speed: 48.0,
                    scale: 1.05,
                    phase: 0.2,
                    kind: FishKind::BlueTang,
                    flee_boost: 0.0,
                },
                Fish {
                    x: 420.0,
                    y_frac: 0.78,
                    dir: -1.0,
                    speed: 58.0,
                    scale: 0.88,
                    phase: 1.7,
                    kind: FishKind::Clownfish,
                    flee_boost: 0.0,
                },
                Fish {
                    x: 640.0,
                    y_frac: 0.68,
                    dir: 1.0,
                    speed: 54.0,
                    scale: 0.84,
                    phase: 3.1,
                    kind: FishKind::Chromis,
                    flee_boost: 0.0,
                },
                Fish {
                    x: 780.0,
                    y_frac: 0.83,
                    dir: -1.0,
                    speed: 44.0,
                    scale: 0.95,
                    phase: 4.4,
                    kind: FishKind::BlueTang,
                    flee_boost: 0.0,
                },
                Fish {
                    x: 520.0,
                    y_frac: 0.72,
                    dir: 1.0,
                    speed: 50.0,
                    scale: 0.78,
                    phase: 5.5,
                    kind: FishKind::Coral,
                    flee_boost: 0.0,
                },
                Fish {
                    x: 310.0,
                    y_frac: 0.86,
                    dir: 1.0,
                    speed: 42.0,
                    scale: 0.82,
                    phase: 2.5,
                    kind: FishKind::GoldTang,
                    flee_boost: 0.0,
                },
            ];

            let pebbles = vec![
                Pebble {
                    x_frac: 0.08,
                    rx: 14.0,
                    ry: 6.5,
                    shade: "#3b3a2e",
                },
                Pebble {
                    x_frac: 0.14,
                    rx: 9.0,
                    ry: 4.5,
                    shade: "#4d4b3c",
                },
                Pebble {
                    x_frac: 0.29,
                    rx: 11.0,
                    ry: 5.0,
                    shade: "#323127",
                },
                Pebble {
                    x_frac: 0.44,
                    rx: 16.0,
                    ry: 6.0,
                    shade: "#424034",
                },
                Pebble {
                    x_frac: 0.58,
                    rx: 10.0,
                    ry: 4.8,
                    shade: "#36352b",
                },
                Pebble {
                    x_frac: 0.73,
                    rx: 15.0,
                    ry: 6.5,
                    shade: "#4b483a",
                },
                Pebble {
                    x_frac: 0.87,
                    rx: 12.0,
                    ry: 5.5,
                    shade: "#39382d",
                },
            ];

            let mut eng = Self {
                window,
                canvas,
                ctx,
                buoy_el,
                frost_el,
                status_el,
                width: 1024.0,
                height: 640.0,
                dpr: 1.0,
                time: 0.0,
                last_ts_ms: 0.0,
                last_status_text: String::new(),
                last_screen_x: sx,
                last_screen_y: sy,
                last_win_vx: 0.0,
                last_win_vy: 0.0,
                win_frames_settled: 0,
                target_tilt_x: 0.0,
                tilt_x: 0.0,
                last_acc_x: 0.0,
                last_acc_y: 0.0,
                has_acc_sample: false,
                water_y: vec![268.0; SPRING_COLS],
                water_vy: vec![0.0; SPRING_COLS],
                bodies: Vec::new(),
                card: DriftingCard {
                    x: 280.0,
                    y: 420.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: -0.09,
                    omega: 0.0,
                    w: 170.0,
                    h: 96.0,
                    density: 0.88,
                },
                drag_idx: None,
                drag_card: false,
                pointer_x: 0.0,
                pointer_y: 0.0,
                pointer_active: false,
                pointer_down_flag: false,
                drag_vx: 0.0,
                drag_vy: 0.0,
                bubbles,
                droplets: Vec::new(),
                snow,
                fish,
                crab: Crab {
                    x: 210.0,
                    dir: 1.0,
                    speed: 24.0,
                    phase: 0.0,
                    scurry: 0.0,
                },
                pebbles,
                winter: false,
                freeze_alpha: 0.0,
                ice_stress: 0.0,
                shattered: false,
                cracks: Vec::new(),
                edge_cracks: Vec::new(),
                shards: Vec::new(),
                rng,
                audio: AudioSynth::new(),
                destroyed: false,
                raf_id: None,
                raf_slot: None,
                resize_cb: None,
                motion_cb: None,
                orient_cb: None,
            };
            eng.resize();
            eng.spawn_bodies(digits);
            eng.seed_edge_cracks();
            Some(eng)
        }

        fn seed_edge_cracks(&mut self) {
            self.edge_cracks.clear();
            // Pre-seed perimeter frost crack tendrils radiating inward from corners & borders
            let origins = [
                (0.0, 0.0, 0.65),
                (1.0, 0.0, PI - 0.65),
                (0.0, 1.0, -0.65),
                (1.0, 1.0, -PI + 0.65),
                (0.5, 0.0, PI * 0.5),
                (0.18, 1.0, -PI * 0.45),
                (0.82, 1.0, -PI * 0.55),
            ];
            for (ci, &(ox, oy, base_ang)) in origins.iter().enumerate() {
                for b in 0..5 {
                    let t0 = 0.12 + (b as f64) * 0.16;
                    let ang = base_ang + self.rng.range(-0.52, 0.52);
                    let len = self.rng.range(0.09, 0.24);
                    let x1 = ox;
                    let y1 = oy;
                    let mx = (x1 + ang.cos() * len * 0.5).clamp(-0.02, 1.02);
                    let my = (y1 + ang.sin() * len * 0.5).clamp(-0.02, 1.02);
                    let ang2 = ang + self.rng.range(-0.45, 0.45);
                    let ex = (mx + ang2.cos() * len * 0.65).clamp(-0.02, 1.02);
                    let ey = (my + ang2.sin() * len * 0.65).clamp(-0.02, 1.02);
                    self.edge_cracks.push(CrackSegment {
                        x1,
                        y1,
                        x2: mx,
                        y2: my,
                        threshold: t0 * if ci < 4 { 0.8 } else { 1.0 },
                        width: self.rng.range(1.4, 2.5),
                        is_viewport_frac: true,
                    });
                    self.edge_cracks.push(CrackSegment {
                        x1: mx,
                        y1: my,
                        x2: ex,
                        y2: ey,
                        threshold: (t0 + 0.12).min(0.95),
                        width: 1.15,
                        is_viewport_frac: true,
                    });
                }
            }
        }

        fn resize(&mut self) {
            let rect = self.canvas.get_bounding_client_rect();
            let w = rect.width().max(320.0);
            let h = rect.height().max(420.0);
            let dpr = self.window.device_pixel_ratio().clamp(1.0, 2.0);
            self.width = w;
            self.height = h;
            self.dpr = dpr;
            self.canvas.set_width((w * dpr) as u32);
            self.canvas.set_height((h * dpr) as u32);

            let base_y = h * WATER_SURFACE_RATIO;
            for y in &mut self.water_y {
                if *y < 40.0 || *y > h * 0.85 {
                    *y = base_y;
                }
            }
            for b in &mut self.bubbles {
                b.x = b.x.min(w - 10.0).max(10.0);
            }
            self.crab.x = self.crab.x.clamp(40.0, w - 40.0);

            let r = (w.min(h) * 0.145).clamp(50.0, 108.0);
            for body in &mut self.bodies {
                body.radius = r;
                body.x = body.x.clamp(r + 16.0, w - r - 16.0);
            }
            self.card.w = (w * 0.21).clamp(112.0, 195.0);
            self.card.h = (self.card.w * 0.56).clamp(64.0, 108.0);
            self.card.x = self
                .card
                .x
                .clamp(self.card.w * 0.5 + 16.0, w - self.card.w * 0.5 - 16.0);
        }

        fn spawn_bodies(&mut self, digits: [String; 3]) {
            let [d0, d1, d2] = digits;
            let r = (self.width.min(self.height) * 0.145).clamp(50.0, 108.0);
            let gap = (self.width * 0.25).clamp(115.0, 235.0);
            let cx = self.width * 0.52;
            let wy = self.height * WATER_SURFACE_RATIO + r * 0.36;
            self.bodies = vec![
                FloatBody {
                    label: d0,
                    x: (cx - gap).clamp(r + 22.0, self.width * 0.35),
                    y: wy - 28.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: -0.14,
                    omega: 0.0,
                    radius: r,
                    density: 0.58,
                },
                FloatBody {
                    label: d1,
                    x: cx,
                    y: wy + 6.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: 0.12,
                    omega: 0.0,
                    radius: r,
                    density: 0.62,
                },
                FloatBody {
                    label: d2,
                    x: (cx + gap).clamp(self.width * 0.65, self.width - r - 22.0),
                    y: wy - 22.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: 0.05,
                    omega: 0.0,
                    radius: r,
                    density: 0.56,
                },
            ];
            self.card.x = (self.width * 0.34).clamp(110.0, self.width * 0.45);
            self.card.y = self.height * (WATER_SURFACE_RATIO + 0.22);
            self.card.angle = -0.09;
        }

        fn set_digits(&mut self, digits: [String; 3]) {
            for (b, lbl) in self.bodies.iter_mut().zip(digits.into_iter()) {
                b.label = lbl;
            }
        }

        fn base_water_y_at(&self, col_frac: f64) -> f64 {
            let base = self.height * WATER_SURFACE_RATIO;
            let tilt_offset = self.tilt_x * (col_frac - 0.5) * self.height * 0.34;
            let swell = (col_frac * 5.2 + self.time * 1.45).sin() * 5.2
                + (col_frac * 10.2 - self.time * 2.05).cos() * 2.4;
            base + tilt_offset
                + if self.winter && !self.shattered {
                    swell * 0.12
                } else {
                    swell
                }
        }

        fn water_y_at_x(&self, x: f64) -> f64 {
            sample_water_y(&self.water_y, self.width, x)
        }

        fn water_slope_at_x(&self, x: f64) -> f64 {
            sample_water_slope(&self.water_y, self.width, x)
        }

        fn splash(&mut self, x: f64, impulse: f64, drops: usize) {
            let col = ((x / self.width) * ((SPRING_COLS - 1) as f64))
                .round()
                .clamp(2.0, (SPRING_COLS - 3) as f64) as usize;
            let damp = if self.winter && !self.shattered {
                0.12
            } else {
                1.0
            };
            self.water_vy[col] += impulse * damp;
            self.water_vy[col - 1] += impulse * 0.65 * damp;
            self.water_vy[col + 1] += impulse * 0.65 * damp;
            self.water_vy[col - 2] += impulse * 0.30 * damp;
            self.water_vy[col + 2] += impulse * 0.30 * damp;

            let wy = self.water_y[col];
            for _ in 0..drops {
                self.droplets.push(Droplet {
                    x: x + self.rng.range(-24.0, 24.0),
                    y: wy - 5.0,
                    vx: self.rng.range(-170.0, 170.0),
                    vy: -self.rng.range(90.0, 290.0) * (0.4 + impulse.abs() / 520.0).min(1.65),
                    r: self.rng.range(1.8, 4.2),
                    life: self.rng.range(0.55, 1.15),
                    icy: self.winter && !self.shattered,
                });
            }
            if impulse.abs() > 140.0 {
                self.audio
                    .play_splash(impulse.abs() / 360.0, js_sys::Date::now());
            }
        }

        fn trigger_shake(&mut self, lateral_strength: f64, vertical_strength: f64) {
            let n = SPRING_COLS;
            let sign = if lateral_strength >= 0.0 { 1.0 } else { -1.0 };
            let scale = if self.winter && !self.shattered {
                0.14
            } else {
                1.0
            };
            for i in 1..(n - 1) {
                let norm = ((i as f64) / ((n - 1) as f64)) - 0.5;
                self.water_vy[i] +=
                    (norm * lateral_strength * 3.4 + sign * vertical_strength * 0.68) * scale;
            }

            let bx = lateral_strength * 1.15;
            let by = -vertical_strength.abs() * 0.72;
            for b in &mut self.bodies {
                b.vx += bx * self.rng.range(0.8, 1.25);
                b.vy += by * self.rng.range(0.7, 1.2);
                b.omega += (bx * 0.011).clamp(-2.8, 2.8);
            }
            self.card.vx += bx * 0.85;
            self.card.vy += by * 0.65;
            self.card.omega += (bx * 0.009).clamp(-2.0, 2.0);

            for _ in 0..16 {
                let x = self.rng.range(self.width * 0.08, self.width * 0.92);
                let col = ((x / self.width) * ((n - 1) as f64)) as usize;
                self.droplets.push(Droplet {
                    x,
                    y: self.water_y[col.min(n - 1)] - 6.0,
                    vx: self.rng.range(-190.0, 190.0) + bx * 0.45,
                    vy: -self.rng.range(120.0, 310.0),
                    r: self.rng.range(1.8, 4.2),
                    life: self.rng.range(0.55, 1.05),
                    icy: self.winter,
                });
            }

            if self.winter && !self.shattered {
                let hit_x = self.rng.range(self.width * 0.16, self.width * 0.84);
                self.apply_ice_stress(hit_x, 0.28);
            } else {
                self.audio.play_splash(1.05, js_sys::Date::now());
            }
        }

        fn apply_ice_stress(&mut self, impact_x: f64, delta: f64) {
            if !self.winter || self.shattered {
                return;
            }
            self.ice_stress = (self.ice_stress + delta).clamp(0.0, 1.0);

            // Radiate sharp jagged Voronoi-like fracture branches across the entire slab thickness
            let surface_y = self.water_y_at_x(impact_x);
            let branch_count = 5 + (self.rng.next_u64() % 4) as usize;
            let base_thresh = (self.ice_stress - delta * 0.72).max(0.02);
            for bi in 0..branch_count {
                let angle = -PI * 0.9
                    + (bi as f64 / branch_count as f64) * PI * 1.8
                    + self.rng.range(-0.28, 0.28);
                let len = self.rng.range(48.0, 165.0);
                let mid_x = (impact_x + angle.cos() * len * 0.5 + self.rng.range(-14.0, 14.0))
                    .clamp(4.0, self.width - 4.0);
                let mid_y = surface_y + (angle.sin() * 24.0).clamp(-14.0, 44.0);
                let end_x = (mid_x + angle.cos() * len * 0.65 + self.rng.range(-18.0, 18.0))
                    .clamp(4.0, self.width - 4.0);
                let end_y = mid_y + (angle.sin() * 28.0).clamp(-16.0, 48.0);

                self.cracks.push(CrackSegment {
                    x1: impact_x,
                    y1: surface_y + self.rng.range(-4.0, 12.0),
                    x2: mid_x,
                    y2: mid_y,
                    threshold: base_thresh,
                    width: 2.1,
                    is_viewport_frac: false,
                });
                self.cracks.push(CrackSegment {
                    x1: mid_x,
                    y1: mid_y,
                    x2: end_x,
                    y2: end_y,
                    threshold: (base_thresh + 0.06).min(0.95),
                    width: 1.35,
                    is_viewport_frac: false,
                });
            }

            // Frost crystal sparks
            for _ in 0..8 {
                self.droplets.push(Droplet {
                    x: impact_x + self.rng.range(-16.0, 16.0),
                    y: surface_y - 3.0,
                    vx: self.rng.range(-130.0, 130.0),
                    vy: -self.rng.range(80.0, 210.0),
                    r: self.rng.range(1.6, 3.4),
                    life: 0.72,
                    icy: true,
                });
            }

            if self.ice_stress >= 1.0 {
                self.shatter_ice(impact_x);
            } else {
                self.audio.play_crack(false, js_sys::Date::now());
            }
        }

        fn shatter_ice(&mut self, center_x: f64) {
            if self.shattered {
                return;
            }
            self.shattered = true;
            self.audio.play_crack(true, js_sys::Date::now());
            self.shards.clear();

            // 24 multi-faceted beveled rigid-body ice chunks across the sheet & sub-surface
            let count = 24usize;
            let seg_w = self.width / (count as f64);
            for i in 0..count {
                let sx = (i as f64 + 0.5) * seg_w + self.rng.range(-12.0, 12.0);
                let sy = self.water_y_at_x(sx.clamp(0.0, self.width)) + self.rng.range(-6.0, 16.0);
                let hw = seg_w * self.rng.range(0.45, 0.78);
                let hh = self.rng.range(10.0, 20.0);
                let pts = vec![
                    (-hw, -hh * self.rng.range(0.55, 1.15)),
                    (hw * 0.25, -hh * self.rng.range(0.8, 1.25)),
                    (hw, -hh * self.rng.range(0.15, 0.5)),
                    (hw * 0.72, hh * self.rng.range(0.65, 1.15)),
                    (-hw * 0.55, hh * self.rng.range(0.75, 1.2)),
                ];
                let dir_from_impact = if sx >= center_x { 1.0 } else { -1.0 };
                self.shards.push(IceShard {
                    x: sx,
                    y: sy,
                    vx: dir_from_impact * self.rng.range(50.0, 190.0) + self.rng.range(-45.0, 45.0),
                    vy: -self.rng.range(90.0, 310.0),
                    angle: self.rng.range(-0.5, 0.5),
                    omega: self.rng.range(-5.5, 5.5),
                    pts,
                    melt: 1.0,
                    density: self.rng.range(0.58, 0.78),
                });
            }

            // Violent blast impulse + spinning kick to 4·0·4 & drifting card
            for i in 1..(SPRING_COLS - 1) {
                let x = ((i as f64) / ((SPRING_COLS - 1) as f64)) * self.width;
                let dist = ((x - center_x).abs() / self.width).clamp(0.0, 1.0);
                self.water_vy[i] += 540.0 * (1.0 - dist * 0.55);
            }
            for b in &mut self.bodies {
                b.vy -= self.rng.range(160.0, 280.0);
                b.vx += (b.x - center_x).signum() * self.rng.range(90.0, 190.0);
                b.omega += self.rng.range(-2.6, 2.6);
            }
            self.card.vy -= 180.0;
            self.card.omega += self.rng.range(-1.8, 1.8);

            for _ in 0..38 {
                let sx = center_x + self.rng.range(-self.width * 0.42, self.width * 0.42);
                let sy = self.water_y_at_x(sx.clamp(0.0, self.width));
                self.droplets.push(Droplet {
                    x: sx,
                    y: sy - 5.0,
                    vx: self.rng.range(-280.0, 280.0),
                    vy: -self.rng.range(150.0, 400.0),
                    r: self.rng.range(2.0, 4.8),
                    life: self.rng.range(0.65, 1.3),
                    icy: true,
                });
            }
        }

        pub fn set_winter(&mut self, on: bool) {
            self.winter = on;
            if on {
                self.reset_ice();
            } else {
                self.ice_stress = 0.0;
                self.shattered = false;
                self.cracks.clear();
            }
        }

        pub fn reset_ice(&mut self) {
            self.ice_stress = 0.0;
            self.shattered = false;
            self.cracks.clear();
            self.shards.clear();
            self.seed_edge_cracks();
            for vy in &mut self.water_vy {
                *vy *= 0.12;
            }
            self.audio.play_crack(false, js_sys::Date::now());
        }

        pub fn set_sound(&mut self, on: bool) {
            self.audio.enabled = on;
            if on {
                self.audio.ensure_ready();
                self.audio.play_splash(0.7, js_sys::Date::now());
            }
        }

        pub fn pointer_down(&mut self, x: f64, y: f64) {
            self.pointer_x = x;
            self.pointer_y = y;
            self.pointer_active = true;
            self.pointer_down_flag = true;
            self.drag_vx = 0.0;
            self.drag_vy = 0.0;
            self.drag_card = false;

            // Check if grabbing one of the 4 / 0 / 4 extruded numerals
            let mut hit: Option<usize> = None;
            let mut best_d = f64::MAX;
            for (i, b) in self.bodies.iter().enumerate() {
                let d = ((b.x - x).powi(2) + (b.y - y).powi(2)).sqrt();
                if d <= b.radius * 1.18 && d < best_d {
                    best_d = d;
                    hit = Some(i);
                }
            }
            if hit.is_some() {
                self.drag_idx = hit;
                return;
            }

            // Or grabbing the drifting underwater card
            if (x - self.card.x).abs() <= self.card.w * 0.55
                && (y - self.card.y).abs() <= self.card.h * 0.58
            {
                self.drag_card = true;
                return;
            }

            let wy = self.water_y_at_x(x);
            if self.winter && !self.shattered && y >= wy - 42.0 {
                self.apply_ice_stress(x, 0.34);
            } else {
                self.splash(x, 420.0, 14);
            }
        }

        pub fn pointer_move(&mut self, x: f64, y: f64, buttons_held: bool) {
            let dx = x - self.pointer_x;
            let dy = y - self.pointer_y;
            self.pointer_x = x;
            self.pointer_y = y;

            if buttons_held || self.pointer_down_flag {
                self.pointer_active = true;
                self.drag_vx = (dx * 44.0).clamp(-860.0, 860.0);
                self.drag_vy = (dy * 44.0).clamp(-860.0, 860.0);

                if let Some(idx) = self.drag_idx {
                    if let Some(b) = self.bodies.get_mut(idx) {
                        b.x = x.clamp(b.radius + 10.0, self.width - b.radius - 10.0);
                        b.y = y.clamp(b.radius + 10.0, self.height - b.radius - 28.0);
                        b.vx = self.drag_vx;
                        b.vy = self.drag_vy;
                    }
                    return;
                }
                if self.drag_card {
                    self.card.x = x.clamp(
                        self.card.w * 0.5 + 10.0,
                        self.width - self.card.w * 0.5 - 10.0,
                    );
                    self.card.y = y.clamp(
                        self.card.h * 0.5 + 10.0,
                        self.height - self.card.h * 0.5 - 24.0,
                    );
                    self.card.vx = self.drag_vx;
                    self.card.vy = self.drag_vy;
                    return;
                }

                let wy = self.water_y_at_x(x);
                if (y - wy).abs() < 80.0 && (dx.abs() + dy.abs()) > 3.0 {
                    if self.winter && !self.shattered {
                        if (dx.abs() + dy.abs()) > 14.0 {
                            self.apply_ice_stress(x, 0.08);
                        }
                    } else {
                        self.splash(x, (dy * 14.0 + dx.abs() * 6.0).clamp(-260.0, 280.0), 3);
                    }
                }
            }
        }

        pub fn pointer_up(&mut self) {
            if let Some(idx) = self.drag_idx.take() {
                if let Some(b) = self.bodies.get_mut(idx) {
                    b.vx = self.drag_vx;
                    b.vy = self.drag_vy;
                    b.omega = (self.drag_vx * 0.009).clamp(-3.5, 3.5);
                }
                self.audio.play_splash(0.85, js_sys::Date::now());
            }
            if self.drag_card {
                self.drag_card = false;
                self.card.vx = self.drag_vx;
                self.card.vy = self.drag_vy;
                self.card.omega = (self.drag_vx * 0.007).clamp(-2.8, 2.8);
                self.audio.play_splash(0.65, js_sys::Date::now());
            }
            self.pointer_active = false;
            self.pointer_down_flag = false;
        }

        fn track_desktop_window_motion(&mut self, dt: f64) {
            let sx = self
                .window
                .screen_x()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(self.last_screen_x);
            let sy = self
                .window
                .screen_y()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(self.last_screen_y);

            let dx = sx - self.last_screen_x;
            let dy = sy - self.last_screen_y;
            self.last_screen_x = sx;
            self.last_screen_y = sy;

            if self.win_frames_settled < 4 {
                self.win_frames_settled += 1;
                if self.win_frames_settled == 2 {
                    self.resize();
                }
                return;
            }
            if dx.abs() > 380.0 || dy.abs() > 380.0 {
                return;
            }

            let vx = dx / dt;
            let vy = dy / dt;
            let ax = (vx - self.last_win_vx) / dt;
            let ay = (vy - self.last_win_vy) / dt;
            self.last_win_vx = vx;
            self.last_win_vy = vy;

            let move_speed = (dx * dx + dy * dy).sqrt();
            if move_speed > 2.0 {
                let lat = (-dx * 22.0 - ax * 0.055).clamp(-480.0, 480.0);
                let vert = (-dy * 12.0 - ay * 0.035).clamp(-320.0, 320.0);

                for i in 1..(SPRING_COLS - 1) {
                    let norm = ((i as f64) / ((SPRING_COLS - 1) as f64)) - 0.5;
                    let scale = if self.winter && !self.shattered {
                        0.12
                    } else {
                        1.0
                    };
                    self.water_vy[i] += (norm * lat + vert * 0.34) * scale * dt * 26.0;
                }
                for (bi, b) in self.bodies.iter_mut().enumerate() {
                    if self.drag_idx != Some(bi) {
                        b.vx += (-dx * 7.8).clamp(-260.0, 260.0);
                        b.vy += (-dy * 5.2).clamp(-190.0, 190.0);
                    }
                }
                if !self.drag_card {
                    self.card.vx += (-dx * 6.0).clamp(-210.0, 210.0);
                    self.card.vy += (-dy * 4.2).clamp(-160.0, 160.0);
                }
                if self.winter && !self.shattered && move_speed > 9.0 {
                    let hit_x = self.rng.range(self.width * 0.14, self.width * 0.86);
                    self.apply_ice_stress(hit_x, (move_speed * 0.012).clamp(0.05, 0.26));
                }
            }
        }

        fn step_and_render(&mut self, ts_ms: f64) {
            if self.destroyed {
                return;
            }
            let raw_dt = if self.last_ts_ms > 0.0 {
                (ts_ms - self.last_ts_ms) * 0.001
            } else {
                0.016
            };
            self.last_ts_ms = ts_ms;
            let dt = raw_dt.clamp(DT_MIN, DT_MAX);
            self.time += dt;

            self.track_desktop_window_motion(dt);
            self.tilt_x += (self.target_tilt_x - self.tilt_x) * (1.0 - (-8.0 * dt).exp());

            let target_freeze = if self.winter && !self.shattered {
                1.0
            } else {
                0.0
            };
            self.freeze_alpha += (target_freeze - self.freeze_alpha) * (1.0 - (-5.2 * dt).exp());

            // 1. Sub-stepped 1D spring-damper wave integration
            let n = SPRING_COLS;
            let sub_dt = dt * 0.5;
            let stiffness = if self.winter && !self.shattered {
                260.0
            } else {
                105.0
            };
            let damping = if self.winter && !self.shattered {
                8.2
            } else {
                1.85
            };
            let spread = if self.winter && !self.shattered {
                0.08
            } else {
                0.26
            };

            for _ in 0..2 {
                for i in 0..n {
                    let target = self.base_water_y_at((i as f64) / ((n - 1) as f64));
                    let disp = self.water_y[i] - target;
                    let acc = -stiffness * disp - damping * self.water_vy[i];
                    self.water_vy[i] += acc * sub_dt;
                    self.water_y[i] += self.water_vy[i] * sub_dt;
                }
                let mut left_d = vec![0.0; n];
                let mut right_d = vec![0.0; n];
                for _pass in 0..2 {
                    for i in 0..n {
                        if i > 0 {
                            left_d[i] = spread * (self.water_y[i] - self.water_y[i - 1]);
                            self.water_vy[i - 1] += left_d[i];
                        }
                        if i + 1 < n {
                            right_d[i] = spread * (self.water_y[i] - self.water_y[i + 1]);
                            self.water_vy[i + 1] += right_d[i];
                        }
                    }
                    for i in 0..n {
                        if i > 0 {
                            self.water_y[i - 1] += left_d[i] * 0.5;
                        }
                        if i + 1 < n {
                            self.water_y[i + 1] += right_d[i] * 0.5;
                        }
                    }
                }
            }

            // 2. Buoyant "4", "0", "4" 3D blocks
            let gravity = 780.0;
            let b_len = self.bodies.len();
            for i in 0..b_len {
                if self.drag_idx == Some(i) {
                    continue;
                }
                let bx = self.bodies[i].x;
                let by = self.bodies[i].y;
                let r = self.bodies[i].radius;
                let density = self.bodies[i].density;
                let local_y = self.water_y_at_x(bx);
                let slope = self.water_slope_at_x(bx);

                let body = &mut self.bodies[i];
                if self.winter && !self.shattered && by + r * 0.35 >= local_y {
                    body.y = body.y.min(local_y - r * 0.14);
                    body.vy = body.vy.min(0.0);
                    body.vx *= (1.0 - 4.5 * dt).max(0.0);
                    body.vx += self.tilt_x * 160.0 * dt;
                    body.angle += (slope * 0.42 - body.angle) * (6.0 * dt).min(1.0);
                } else {
                    let prev_submerged = (by + r - local_y) / (r * 2.0);
                    let submerged = prev_submerged.clamp(0.0, 1.0);
                    let buoy_force = (submerged / density) * gravity;
                    body.vy += (gravity - buoy_force) * dt;
                    body.vx += self.tilt_x * 280.0 * dt;

                    let lin_damp = if submerged > 0.0 { 2.6 } else { 0.32 };
                    body.vx *= (1.0 - lin_damp * dt).max(0.0);
                    body.vy *= (1.0 - lin_damp * dt).max(0.0);

                    let prev_vy = body.vy;
                    body.x += body.vx * dt;
                    body.y += body.vy * dt;

                    let target_ang = slope * 0.72 + ((i as f64 - 1.0) * -0.08);
                    body.omega += (target_ang - body.angle) * 8.5 * dt;
                    body.omega *= (1.0 - 3.8 * dt).max(0.0);
                    body.angle = (body.angle + body.omega * dt).clamp(-0.78, 0.78);

                    if prev_submerged < 0.08
                        && ((body.y + r - local_y) / (r * 2.0)) >= 0.08
                        && prev_vy > 110.0
                    {
                        let impact_x = body.x;
                        let impulse = (prev_vy * 0.72).min(420.0);
                        self.splash(impact_x, impulse, 9);
                    }
                }

                let min_x = self.bodies[i].radius + 14.0;
                let max_x = self.width - self.bodies[i].radius - 14.0;
                if self.bodies[i].x < min_x {
                    self.bodies[i].x = min_x;
                    self.bodies[i].vx = self.bodies[i].vx.abs() * 0.58;
                } else if self.bodies[i].x > max_x {
                    self.bodies[i].x = max_x;
                    self.bodies[i].vx = -self.bodies[i].vx.abs() * 0.58;
                }
                let max_y = self.height - self.bodies[i].radius * 0.9 - 22.0;
                if self.bodies[i].y > max_y {
                    self.bodies[i].y = max_y;
                    self.bodies[i].vy = -self.bodies[i].vy.abs() * 0.35;
                }
            }

            // Digit-to-digit elastic collision separation
            for i in 0..b_len {
                for j in (i + 1)..b_len {
                    let dx = self.bodies[j].x - self.bodies[i].x;
                    let dy = self.bodies[j].y - self.bodies[i].y;
                    let dist = (dx * dx + dy * dy).sqrt().max(0.001);
                    let min_dist = (self.bodies[i].radius + self.bodies[j].radius) * 0.94;
                    if dist < min_dist {
                        let nx = dx / dist;
                        let ny = dy / dist;
                        let overlap = (min_dist - dist) * 0.5;
                        if self.drag_idx != Some(i) {
                            self.bodies[i].x -= nx * overlap;
                            self.bodies[i].y -= ny * overlap;
                        }
                        if self.drag_idx != Some(j) {
                            self.bodies[j].x += nx * overlap;
                            self.bodies[j].y += ny * overlap;
                        }
                        let rel_v = (self.bodies[j].vx - self.bodies[i].vx) * nx
                            + (self.bodies[j].vy - self.bodies[i].vy) * ny;
                        if rel_v < 0.0 {
                            let impulse = -rel_v * 0.65;
                            self.bodies[i].vx -= nx * impulse;
                            self.bodies[i].vy -= ny * impulse;
                            self.bodies[j].vx += nx * impulse;
                            self.bodies[j].vy += ny * impulse;
                        }
                    }
                }
            }

            // 2b. Underwater drifting glass card physics
            if !self.drag_card {
                let cx = self.card.x;
                let cy = self.card.y;
                let wy = self.water_y_at_x(cx);
                let sl = self.water_slope_at_x(cx);
                let card = &mut self.card;
                let sub = ((cy + card.h * 0.5 - wy) / card.h).clamp(0.0, 1.0);
                let buoy = (sub / card.density) * gravity;
                card.vy += (gravity - buoy) * dt;
                card.vx += self.tilt_x * 220.0 * dt + (self.time * 0.85).sin() * 18.0 * dt;
                let damp = if sub > 0.0 { 3.2 } else { 0.4 };
                card.vx *= (1.0 - damp * dt).max(0.0);
                card.vy *= (1.0 - damp * dt).max(0.0);
                card.x += card.vx * dt;
                card.y += card.vy * dt;
                let target_a = sl * 0.5 - 0.06 + (self.time * 1.1).sin() * 0.04;
                card.omega += (target_a - card.angle) * 7.0 * dt;
                card.omega *= (1.0 - 3.8 * dt).max(0.0);
                card.angle = (card.angle + card.omega * dt).clamp(-0.65, 0.65);

                let half_w = card.w * 0.5 + 18.0;
                if card.x < half_w {
                    card.x = half_w;
                    card.vx = card.vx.abs() * 0.55;
                } else if card.x > self.width - half_w {
                    card.x = self.width - half_w;
                    card.vx = -card.vx.abs() * 0.55;
                }
                let floor_y = self.height - card.h * 0.5 - 26.0;
                if card.y > floor_y {
                    card.y = floor_y;
                    card.vy = -card.vy.abs() * 0.3;
                }
            }

            // 3. Autonomous reef fish fleeing pointer & seabed crab
            let w = self.width;
            let h = self.height;
            let px = self.pointer_x;
            let py = self.pointer_y;
            let active_ptr = self.pointer_active;
            for f in &mut self.fish {
                let fy = h * f.y_frac + (self.time * 1.8 + f.phase).sin() * 9.0;
                let d_ptr = ((f.x - px).powi(2) + (fy - py).powi(2)).sqrt();
                if d_ptr < 145.0 {
                    f.dir = if f.x >= px { 1.0 } else { -1.0 };
                    f.flee_boost = if active_ptr { 210.0 } else { 130.0 };
                } else {
                    f.flee_boost *= (1.0 - 2.6 * dt).max(0.0);
                }
                f.x += f.dir * (f.speed + f.flee_boost) * dt;
                if f.x > w - 42.0 {
                    f.x = w - 42.0;
                    f.dir = -1.0;
                } else if f.x < 42.0 {
                    f.x = 42.0;
                    f.dir = 1.0;
                }
            }

            let crab_y = h - 24.0;
            let d_crab = ((self.crab.x - px).powi(2) + (crab_y - py).powi(2)).sqrt();
            if d_crab < 105.0 {
                self.crab.dir = if self.crab.x >= px { 1.0 } else { -1.0 };
                self.crab.scurry = 105.0;
            } else {
                self.crab.scurry *= (1.0 - 2.4 * dt).max(0.0);
            }
            self.crab.phase += dt * (7.0 + self.crab.scurry * 0.12);
            self.crab.x += self.crab.dir * (self.crab.speed + self.crab.scurry) * dt;
            if self.crab.x > w * 0.68 {
                self.crab.x = w * 0.68;
                self.crab.dir = -1.0;
            } else if self.crab.x < 48.0 {
                self.crab.x = 48.0;
                self.crab.dir = 1.0;
            }

            // 4. Bubbles, splash droplets, heavy winter snow & rigid-body shards
            let water_y_slice = &self.water_y;
            let rng = &mut self.rng;
            for b in &mut self.bubbles {
                b.y -= b.vy * dt;
                b.wobble += dt * 3.0;
                b.x += b.wobble.sin() * 14.0 * dt;
                if b.y < sample_water_y(water_y_slice, w, b.x) + 6.0 {
                    b.y = h - rng.range(16.0, 42.0);
                    b.x = rng.range(24.0, (w - 24.0).max(48.0));
                }
            }

            for d in &mut self.droplets {
                d.vy += gravity * dt;
                d.x += d.vx * dt;
                d.y += d.vy * dt;
                d.life -= dt;
            }
            self.droplets.retain(|d| d.life > 0.0 && d.y < h + 20.0);

            if self.winter {
                let snow = &mut self.snow;
                let time_now = self.time;
                for s in snow.iter_mut() {
                    s.y += s.vy * dt;
                    s.x += (s.vx + (time_now * 1.4 + s.y * 0.02).sin() * 20.0) * dt;
                    if s.y > h * 0.48 {
                        s.y = -8.0;
                        s.x = rng.range(0.0, w);
                    }
                    if s.x > w + 10.0 {
                        s.x = -8.0;
                    } else if s.x < -10.0 {
                        s.x = w + 8.0;
                    }
                }
            }

            if !self.shards.is_empty() {
                let shard_count = self.shards.len();
                for si in 0..shard_count {
                    let sx = self.shards[si].x;
                    let wy = sample_water_y(&self.water_y, w, sx);
                    let slope = sample_water_slope(&self.water_y, w, sx);
                    let shard = &mut self.shards[si];
                    let depth = ((shard.y + 10.0 - wy) / 26.0).clamp(0.0, 1.0);
                    let buoy = (depth / shard.density) * gravity;
                    shard.vy += (gravity - buoy) * dt;
                    let damp = if depth > 0.0 { 2.9 } else { 0.25 };
                    shard.vx *= (1.0 - damp * dt).max(0.0);
                    shard.vy *= (1.0 - damp * dt).max(0.0);
                    shard.x += shard.vx * dt;
                    shard.y += shard.vy * dt;
                    shard.omega += (slope * 0.85 - shard.angle) * 4.5 * dt;
                    shard.omega *= (1.0 - 3.2 * dt).max(0.0);
                    shard.angle += shard.omega * dt;
                    shard.melt -= dt * 0.075;
                }
                self.shards.retain(|s| s.melt > 0.02);
            }

            self.sync_dom_overlays();
            self.render_scene();
        }

        fn sync_dom_overlays(&mut self) {
            if let Some(ref buoy) = self.buoy_el {
                let cx = self.width * 0.56;
                let wy = self.water_y_at_x(cx);
                let slope = self.water_slope_at_x(cx);
                let tilt_deg = (slope * 22.0).clamp(-11.0, 11.0);
                let buoy_top = (wy - 22.0).clamp(150.0, self.height - 96.0);
                let tf = format!("translate(-50%, {buoy_top:.1}px) rotate({tilt_deg:.2}deg)");
                let _ = buoy.style().set_property("transform", &tf);
            }

            if let Some(ref frost) = self.frost_el {
                let alpha_str = format!("{:.3}", self.freeze_alpha);
                let _ = frost.style().set_property("opacity", &alpha_str);
            }

            if let Some(ref status_el) = self.status_el {
                let next_text = if !self.winter {
                    String::new()
                } else if self.shattered {
                    "Ice shattered · waves unlocked".to_string()
                } else if self.ice_stress > 0.01 {
                    let pct = ((self.ice_stress * 100.0).round() as u32).min(99);
                    format!("Cracking ice {pct}% — keep shaking!")
                } else {
                    "Winter Edition · Shake or tap to break the ice".to_string()
                };
                if next_text != self.last_status_text {
                    status_el.set_inner_html(&next_text);
                    let _ = status_el.set_attribute(
                        "data-visible",
                        if next_text.is_empty() {
                            "false"
                        } else {
                            "true"
                        },
                    );
                    self.last_status_text = next_text;
                }
            }
        }

        fn render_scene(&self) {
            let ctx = &self.ctx;
            let w = self.width;
            let h = self.height;

            let _ = ctx.set_transform(self.dpr, 0.0, 0.0, self.dpr, 0.0, 0.0);
            ctx.clear_rect(0.0, 0.0, w, h);

            // 1. Deep Abyssal Obsidian Sky (matches the pitch-charcoal studio backdrop of 404.mp4)
            let sky = ctx.create_linear_gradient(0.0, 0.0, 0.0, h * WATER_SURFACE_RATIO + 40.0);
            if self.winter {
                let _ = sky.add_color_stop(0.0, "#020508");
                let _ = sky.add_color_stop(0.65, "#07131a");
                let _ = sky.add_color_stop(1.0, "#102833");
            } else {
                let _ = sky.add_color_stop(0.0, "#020508");
                let _ = sky.add_color_stop(0.68, "#071014");
                let _ = sky.add_color_stop(1.0, "#0e2226");
            }
            ctx.set_fill_style_canvas_gradient(&sky);
            ctx.fill_rect(0.0, 0.0, w, h);

            // Subtle overhead misty studio vignette glow centered behind headline
            let mist = ctx.create_linear_gradient(0.0, 0.0, 0.0, h * WATER_SURFACE_RATIO);
            let _ = mist.add_color_stop(0.0, "rgba(148, 210, 200, 0.0)");
            let _ = mist.add_color_stop(0.7, "rgba(148, 210, 200, 0.04)");
            let _ = mist.add_color_stop(1.0, "rgba(186, 230, 224, 0.11)");
            ctx.set_fill_style_canvas_gradient(&mist);
            ctx.fill_rect(0.0, 0.0, w, h * WATER_SURFACE_RATIO + 20.0);

            // 2. Sea-Glass Aquarium Volume (Back Wave, Volumetric Caustic Rays, Lush Kelp)
            self.draw_back_wave();
            self.draw_god_rays();
            self.draw_kelp();

            // 3. Underwater Drifting Glass Card & Reef Fish + Seabed Sand & Crab
            self.draw_drifting_card();
            self.draw_fish();

            // 4. Massive 3D-Extruded "4 0 4" Glass/Chalk Blocks
            self.draw_bodies();

            // 5. Front Sea-Glass Tank Film + Thick Glassy Meniscus Crest + Seafloor Caustics & Crab
            self.draw_front_wave();
            self.draw_seabed();
            self.draw_crab();
            self.draw_bubbles();

            // 6. Winter Ice Slab + Perimeter/Waterline Webbed Voronoi Cracks + 24 Polygon Shards + Snow
            if self.winter && !self.shattered && self.freeze_alpha > 0.03 {
                self.draw_ice_crust();
            }
            if self.winter && self.freeze_alpha > 0.1 {
                self.draw_viewport_frost_cracks();
            }
            self.draw_shards();
            self.draw_droplets();
            if self.winter {
                self.draw_snow();
            }
        }

        fn trace_wave_surface(&self, y_offset: f64) {
            let ctx = &self.ctx;
            let n = SPRING_COLS;
            let step = self.width / ((n - 1) as f64);

            ctx.move_to(0.0, self.water_y[0] + y_offset);
            for i in 0..(n - 1) {
                let x0 = (i as f64) * step;
                let y0 = self.water_y[i] + y_offset;
                let x1 = ((i + 1) as f64) * step;
                let y1 = self.water_y[i + 1] + y_offset;
                let mx = (x0 + x1) * 0.5;
                let my = (y0 + y1) * 0.5;
                ctx.quadratic_curve_to(x0, y0, mx, my);
            }
            ctx.line_to(self.width, self.water_y[n - 1] + y_offset);
        }

        fn draw_back_wave(&self) {
            let ctx = &self.ctx;
            let h = self.height;
            ctx.save();
            ctx.begin_path();
            ctx.move_to(0.0, h);
            let n = SPRING_COLS;
            let step = self.width / ((n - 1) as f64);
            for i in 0..n {
                let x = (i as f64) * step;
                let phase = (x * 0.016 - self.time * 1.9).sin() * 5.5;
                let y = self.water_y[i] - 11.0 + phase;
                ctx.line_to(x, y);
            }
            ctx.line_to(self.width, h);
            ctx.close_path();

            let grad = ctx.create_linear_gradient(0.0, h * 0.35, 0.0, h);
            if self.winter {
                let _ = grad.add_color_stop(0.0, "rgba(38, 92, 108, 0.52)");
                let _ = grad.add_color_stop(1.0, "rgba(7, 22, 26, 0.96)");
            } else {
                let _ = grad.add_color_stop(0.0, "rgba(32, 76, 80, 0.50)");
                let _ = grad.add_color_stop(1.0, "rgba(6, 20, 21, 0.96)");
            }
            ctx.set_fill_style_canvas_gradient(&grad);
            ctx.fill();
            ctx.restore();
        }

        fn draw_god_rays(&self) {
            let ctx = &self.ctx;
            let w = self.width;
            let h = self.height;
            ctx.save();
            for i in 0..6 {
                let fi = i as f64;
                let top_x = w * (0.08 + fi * 0.165) + (self.time * 0.42 + fi).sin() * 26.0;
                let top_y = self.water_y_at_x(top_x.clamp(0.0, w));
                let bot_x = top_x + 65.0 + (self.time * 0.32 + fi * 0.7).cos() * 30.0;
                let half_top = 16.0 + fi * 3.5;
                let half_bot = 74.0 + fi * 12.0;

                let ray = ctx.create_linear_gradient(top_x, top_y, bot_x, h * 0.95);
                if self.winter {
                    let _ = ray.add_color_stop(0.0, "rgba(210, 240, 250, 0.14)");
                    let _ = ray.add_color_stop(0.7, "rgba(125, 211, 228, 0.05)");
                } else {
                    let _ = ray.add_color_stop(0.0, "rgba(185, 225, 216, 0.16)");
                    let _ = ray.add_color_stop(0.7, "rgba(94, 175, 165, 0.05)");
                }
                let _ = ray.add_color_stop(1.0, "rgba(15, 50, 50, 0.0)");

                ctx.set_fill_style_canvas_gradient(&ray);
                ctx.begin_path();
                ctx.move_to(top_x - half_top, top_y);
                ctx.line_to(top_x + half_top, top_y);
                ctx.line_to(bot_x + half_bot, h * 0.96);
                ctx.line_to(bot_x - half_bot, h * 0.96);
                ctx.close_path();
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_kelp(&self) {
            let ctx = &self.ctx;
            let h = self.height;
            let clusters = [
                (0.04, 130.0, 9.0),
                (0.075, 165.0, 10.5),
                (0.11, 118.0, 8.0),
                (0.16, 95.0, 7.0),
                (0.74, 110.0, 7.5),
                (0.84, 145.0, 9.5),
                (0.90, 178.0, 11.0),
                (0.95, 135.0, 8.5),
            ];
            ctx.save();
            ctx.set_line_cap("round");
            for (idx, &(frac, base_h, lw)) in clusters.iter().enumerate() {
                let x0 = self.width * frac;
                let sway1 = (self.time * 1.45 + (idx as f64) * 1.1).sin() * 19.0;
                let sway2 = (self.time * 1.9 + (idx as f64) * 0.8).cos() * 12.0;
                let y0 = h - 18.0;
                let y_mid = y0 - base_h * 0.52;
                let y_top = y0 - base_h;

                ctx.set_stroke_style_str(if idx % 2 == 0 {
                    "rgba(32, 102, 74, 0.68)"
                } else {
                    "rgba(48, 132, 92, 0.56)"
                });
                ctx.set_line_width(lw);
                ctx.begin_path();
                ctx.move_to(x0, y0);
                ctx.quadratic_curve_to(x0 + sway1 * 0.65, y_mid, x0 + sway1 + sway2 * 0.4, y_top);
                ctx.stroke();
            }
            ctx.restore();
        }

        fn draw_drifting_card(&self) {
            let ctx = &self.ctx;
            let c = &self.card;
            ctx.save();
            let _ = ctx.translate(c.x, c.y);
            let _ = ctx.rotate(c.angle);

            let hw = c.w * 0.5;
            let hh = c.h * 0.5;

            // Frosted underwater card shell
            let bg = ctx.create_linear_gradient(0.0, -hh, 0.0, hh);
            let _ = bg.add_color_stop(0.0, "rgba(22, 46, 56, 0.72)");
            let _ = bg.add_color_stop(1.0, "rgba(9, 24, 30, 0.86)");
            ctx.set_fill_style_canvas_gradient(&bg);
            ctx.fill_rect(-hw, -hh, c.w, c.h);

            // Subtle sunset horizon band inside miniature studio preview
            let art = ctx.create_linear_gradient(-hw + 8.0, -hh + 8.0, hw - 8.0, hh * 0.35);
            let _ = art.add_color_stop(0.0, "rgba(56, 189, 248, 0.36)");
            let _ = art.add_color_stop(0.55, "rgba(251, 146, 60, 0.38)");
            let _ = art.add_color_stop(1.0, "rgba(15, 23, 42, 0.48)");
            ctx.set_fill_style_canvas_gradient(&art);
            ctx.fill_rect(-hw + 8.0, -hh + 8.0, c.w - 16.0, c.h * 0.48);

            // Specular border
            ctx.set_line_width(1.6);
            ctx.set_stroke_style_str("rgba(186, 230, 238, 0.42)");
            ctx.stroke_rect(-hw, -hh, c.w, c.h);

            // Card micro label
            ctx.set_font("700 10px 'Inter', system-ui, sans-serif");
            ctx.set_text_align("left");
            ctx.set_text_baseline("middle");
            ctx.set_fill_style_str("rgba(241, 245, 249, 0.88)");
            let _ = ctx.fill_text("FastMojo Studio Kit", -hw + 10.0, hh - 22.0);
            ctx.set_font("500 8px 'Inter', system-ui, sans-serif");
            ctx.set_fill_style_str("rgba(148, 210, 216, 0.78)");
            let _ = ctx.fill_text("Local Offline Engine", -hw + 10.0, hh - 10.0);

            ctx.restore();
        }

        fn draw_fish(&self) {
            let ctx = &self.ctx;
            let h = self.height;
            for f in &self.fish {
                let y = h * f.y_frac + (self.time * 1.8 + f.phase).sin() * 9.0;
                let wag = (self.time * (8.0 + f.flee_boost * 0.08) + f.phase).sin() * 0.35;
                let (body_col, accent_col, tail_col, stripe) = match f.kind {
                    FishKind::BlueTang => ("#2563eb", "#1e3a8a", "#facc15", true),
                    FishKind::Clownfish => ("#ea580c", "#ffffff", "#fb923c", true),
                    FishKind::Chromis => ("#38bdf8", "#bae6fd", "#0ea5e9", false),
                    FishKind::Coral => ("#fb7185", "#ffe4e6", "#f43f5e", false),
                    FishKind::GoldTang => ("#eab308", "#fef08a", "#ca8a04", false),
                };

                ctx.save();
                let _ = ctx.translate(f.x, y);
                let _ = ctx.scale(f.dir * f.scale, f.scale);

                // Tail fin
                ctx.save();
                let _ = ctx.translate(-14.0, 0.0);
                let _ = ctx.rotate(wag);
                ctx.set_fill_style_str(tail_col);
                ctx.begin_path();
                ctx.move_to(0.0, 0.0);
                ctx.line_to(-12.0, -8.0);
                ctx.line_to(-9.5, 0.0);
                ctx.line_to(-12.0, 8.0);
                ctx.close_path();
                ctx.fill();
                ctx.restore();

                // Dorsal fin
                ctx.set_fill_style_str(body_col);
                ctx.begin_path();
                ctx.move_to(-5.0, -7.0);
                ctx.line_to(2.0, -13.0);
                ctx.line_to(8.0, -6.5);
                ctx.close_path();
                ctx.fill();

                // Main body
                ctx.set_fill_style_str(body_col);
                ctx.begin_path();
                let _ = ctx.ellipse(0.0, 0.0, 16.5, 9.5, 0.0, 0.0, TAU);
                ctx.fill();

                if stripe {
                    ctx.set_stroke_style_str(accent_col);
                    ctx.set_line_width(3.0);
                    ctx.begin_path();
                    ctx.move_to(1.0, -7.5);
                    ctx.quadratic_curve_to(-2.0, 0.0, 1.0, 7.5);
                    ctx.stroke();
                }

                // Eye
                ctx.set_fill_style_str("#ffffff");
                ctx.begin_path();
                let _ = ctx.arc(9.5, -2.0, 2.6, 0.0, TAU);
                ctx.fill();
                ctx.set_fill_style_str("#0f172a");
                ctx.begin_path();
                let _ = ctx.arc(10.2, -2.0, 1.25, 0.0, TAU);
                ctx.fill();
                ctx.restore();
            }
        }

        fn draw_crab(&self) {
            let ctx = &self.ctx;
            let x = self.crab.x;
            let y = self.height - 26.0;
            let leg_swing = self.crab.phase.sin() * 4.0;

            ctx.save();
            let _ = ctx.translate(x, y);

            // Ground shadow on sandy hill
            ctx.set_fill_style_str("rgba(4, 10, 12, 0.45)");
            ctx.begin_path();
            let _ = ctx.ellipse(0.0, 11.0, 20.0, 5.0, 0.0, 0.0, TAU);
            ctx.fill();

            // Jointed legs
            ctx.set_stroke_style_str("#c2410c");
            ctx.set_line_width(3.0);
            ctx.set_line_cap("round");
            for side in [-1.0_f64, 1.0_f64] {
                for l in 0..3 {
                    let fl = l as f64;
                    let sx = side * (9.0 + fl * 5.0);
                    let stride = if l % 2 == 0 { leg_swing } else { -leg_swing };
                    ctx.begin_path();
                    ctx.move_to(sx, 2.0);
                    ctx.line_to(sx + side * 7.5, 7.5 + stride * 0.35);
                    ctx.line_to(sx + side * 11.0, 12.5 + stride * 0.6);
                    ctx.stroke();
                }
            }

            // Claws
            let pinch = (self.time * 4.2).sin().abs() * 3.5;
            for side in [-1.0_f64, 1.0_f64] {
                ctx.set_stroke_style_str("#ea580c");
                ctx.set_line_width(3.4);
                ctx.begin_path();
                ctx.move_to(side * 12.0, -4.0);
                ctx.line_to(side * 21.0, -12.0 - pinch * 0.4);
                ctx.stroke();

                ctx.set_fill_style_str("#f97316");
                ctx.begin_path();
                let _ = ctx.arc(side * 22.5, -14.0 - pinch * 0.4, 5.2, 0.0, TAU);
                ctx.fill();
            }

            // Carapace shell
            let shell = ctx.create_linear_gradient(0.0, -10.0, 0.0, 10.0);
            let _ = shell.add_color_stop(0.0, "#fb923c");
            let _ = shell.add_color_stop(1.0, "#c2410c");
            ctx.set_fill_style_canvas_gradient(&shell);
            ctx.begin_path();
            let _ = ctx.ellipse(0.0, 0.0, 16.5, 10.0, 0.0, 0.0, TAU);
            ctx.fill();

            // Eyestalks
            for side in [-1.0_f64, 1.0_f64] {
                ctx.set_fill_style_str("#ffffff");
                ctx.begin_path();
                let _ = ctx.arc(side * 5.5, -10.5, 2.7, 0.0, TAU);
                ctx.fill();
                ctx.set_fill_style_str("#0f172a");
                ctx.begin_path();
                let _ = ctx.arc(side * 5.5, -10.5, 1.2, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_bodies(&self) {
            let ctx = &self.ctx;
            for b in &self.bodies {
                let font_px = (b.radius * 2.35).round();
                ctx.save();
                let _ = ctx.translate(b.x, b.y);
                let _ = ctx.rotate(b.angle);

                ctx.set_font(&format!("800 {font_px}px 'Inter', system-ui, sans-serif"));
                ctx.set_text_align("center");
                ctx.set_text_baseline("middle");

                // 10-step 3D extruded depth block wall (creates solid 3D geometric silhouette)
                for step in (1..=10).rev() {
                    let s = step as f64;
                    let shade = if step > 5 {
                        "rgba(24, 56, 62, 0.92)"
                    } else {
                        "rgba(66, 108, 114, 0.95)"
                    };
                    ctx.set_fill_style_str(shade);
                    let _ = ctx.fill_text(&b.label, s * 1.15, s * 1.35);
                }

                // Matte chalk/ice-glass front face gradient
                let g = ctx.create_linear_gradient(0.0, -b.radius, 0.0, b.radius);
                if self.winter {
                    let _ = g.add_color_stop(0.0, "#ffffff");
                    let _ = g.add_color_stop(0.5, "#dbeafe");
                    let _ = g.add_color_stop(1.0, "#93c5fd");
                } else {
                    let _ = g.add_color_stop(0.0, "#f8fafc");
                    let _ = g.add_color_stop(0.45, "#dce8ea");
                    let _ = g.add_color_stop(1.0, "#8eb2b8");
                }

                ctx.set_fill_style_canvas_gradient(&g);
                let _ = ctx.fill_text(&b.label, 0.0, 0.0);

                // Crisp rim highlight
                ctx.set_line_width(2.2);
                ctx.set_stroke_style_str("rgba(255, 255, 255, 0.78)");
                let _ = ctx.stroke_text(&b.label, 0.0, 0.0);

                ctx.restore();
            }
        }

        fn draw_front_wave(&self) {
            let ctx = &self.ctx;
            let h = self.height;
            let n = SPRING_COLS;
            let step = self.width / ((n - 1) as f64);

            // Translucent front water tank volume
            ctx.save();
            ctx.begin_path();
            ctx.move_to(0.0, h);
            self.trace_wave_surface(0.0);
            ctx.line_to(self.width, h);
            ctx.close_path();

            let grad = ctx.create_linear_gradient(0.0, h * WATER_SURFACE_RATIO - 10.0, 0.0, h);
            if self.winter {
                let _ = grad.add_color_stop(0.0, "rgba(148, 210, 224, 0.34)");
                let _ = grad.add_color_stop(0.32, "rgba(32, 94, 112, 0.42)");
                let _ = grad.add_color_stop(1.0, "rgba(6, 24, 30, 0.74)");
            } else {
                let _ = grad.add_color_stop(0.0, "rgba(130, 195, 188, 0.32)");
                let _ = grad.add_color_stop(0.36, "rgba(28, 76, 78, 0.44)");
                let _ = grad.add_color_stop(1.0, "rgba(6, 22, 22, 0.76)");
            }
            ctx.set_fill_style_canvas_gradient(&grad);
            ctx.fill();
            ctx.restore();

            // Thick glassy-white water meniscus band (gives the 3D cross-section surface depth)
            ctx.save();
            ctx.begin_path();
            self.trace_wave_surface(-3.5);
            for i in (0..n).rev() {
                let x = (i as f64) * step;
                ctx.line_to(x, self.water_y[i] + 5.5);
            }
            ctx.close_path();
            ctx.set_fill_style_str(if self.winter {
                "rgba(224, 244, 255, 0.45)"
            } else {
                "rgba(208, 234, 228, 0.40)"
            });
            ctx.fill();

            // Crisp top meniscus highlight line
            ctx.begin_path();
            self.trace_wave_surface(-3.0);
            ctx.set_line_width(2.4);
            ctx.set_stroke_style_str("rgba(240, 253, 250, 0.85)");
            ctx.stroke();
            ctx.restore();
        }

        fn draw_seabed(&self) {
            let ctx = &self.ctx;
            let w = self.width;
            let h = self.height;
            ctx.save();
            ctx.begin_path();
            ctx.move_to(0.0, h);
            ctx.line_to(0.0, h - 22.0);
            ctx.quadratic_curve_to(w * 0.16, h - 40.0, w * 0.34, h - 22.0);
            ctx.quadratic_curve_to(w * 0.62, h - 10.0, w * 0.84, h - 28.0);
            ctx.quadratic_curve_to(w * 0.94, h - 34.0, w, h - 22.0);
            ctx.line_to(w, h);
            ctx.close_path();

            let floor_grad = ctx.create_linear_gradient(0.0, h - 40.0, 0.0, h);
            let _ = floor_grad.add_color_stop(0.0, "#474434");
            let _ = floor_grad.add_color_stop(0.55, "#23251d");
            let _ = floor_grad.add_color_stop(1.0, "#0b100e");
            ctx.set_fill_style_canvas_gradient(&floor_grad);
            ctx.fill();

            // Shimmering floor caustics highlight band
            ctx.set_line_width(1.6);
            ctx.set_stroke_style_str("rgba(167, 224, 212, 0.16)");
            for k in 0..4 {
                let fx = w * (0.12 + k as f64 * 0.22) + (self.time * 1.1 + k as f64).sin() * 18.0;
                ctx.begin_path();
                let _ = ctx.ellipse(fx, h - 18.0, 38.0, 4.5, 0.0, 0.0, TAU);
                ctx.stroke();
            }

            // Rounded river pebbles
            for p in &self.pebbles {
                let px = w * p.x_frac;
                let py = h - 14.0;
                ctx.set_fill_style_str(p.shade);
                ctx.begin_path();
                let _ = ctx.ellipse(px, py, p.rx, p.ry, 0.0, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_bubbles(&self) {
            let ctx = &self.ctx;
            ctx.save();
            for b in &self.bubbles {
                ctx.set_stroke_style_str("rgba(208, 240, 236, 0.45)");
                ctx.set_line_width(1.2);
                ctx.begin_path();
                let _ = ctx.arc(b.x, b.y, b.r, 0.0, TAU);
                ctx.stroke();

                ctx.set_fill_style_str("rgba(255, 255, 255, 0.36)");
                ctx.begin_path();
                let _ = ctx.arc(b.x - b.r * 0.3, b.y - b.r * 0.3, b.r * 0.28, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_ice_crust(&self) {
            let ctx = &self.ctx;
            let alpha = self.freeze_alpha;
            let n = SPRING_COLS;
            let step = self.width / ((n - 1) as f64);

            ctx.save();
            ctx.set_global_alpha(alpha);
            ctx.begin_path();
            self.trace_wave_surface(-10.0);
            for i in (0..n).rev() {
                let x = (i as f64) * step;
                let y = self.water_y[i] + 22.0;
                ctx.line_to(x, y);
            }
            ctx.close_path();

            let ice_g = ctx.create_linear_gradient(
                0.0,
                self.height * WATER_SURFACE_RATIO - 14.0,
                0.0,
                self.height * WATER_SURFACE_RATIO + 28.0,
            );
            let _ = ice_g.add_color_stop(0.0, "rgba(244, 250, 255, 0.90)");
            let _ = ice_g.add_color_stop(0.45, "rgba(186, 224, 244, 0.72)");
            let _ = ice_g.add_color_stop(1.0, "rgba(115, 185, 212, 0.54)");
            ctx.set_fill_style_canvas_gradient(&ice_g);
            ctx.fill();

            // Glacial specular ridges & hanging frost crystals under the slab
            ctx.set_line_width(2.2);
            ctx.set_stroke_style_str("rgba(255, 255, 255, 0.92)");
            ctx.stroke();

            ctx.set_fill_style_str("rgba(224, 244, 255, 0.45)");
            for i in (4..n - 4).step_by(6) {
                let ix = (i as f64) * step;
                let iy = self.water_y[i] + 20.0;
                let icicle_h = 8.0 + ((i * 7) % 16) as f64;
                ctx.begin_path();
                ctx.move_to(ix - 5.0, iy);
                ctx.line_to(ix, iy + icicle_h);
                ctx.line_to(ix + 5.0, iy);
                ctx.close_path();
                ctx.fill();
            }

            // Procedural stress fracture lines across the slab
            if !self.cracks.is_empty() {
                ctx.set_line_cap("round");
                for c in &self.cracks {
                    if self.ice_stress >= c.threshold {
                        ctx.set_stroke_style_str("rgba(255, 255, 255, 0.96)");
                        ctx.set_line_width(c.width);
                        ctx.begin_path();
                        ctx.move_to(c.x1, c.y1);
                        ctx.line_to(c.x2, c.y2);
                        ctx.stroke();
                    }
                }
            }
            ctx.restore();
        }

        fn draw_viewport_frost_cracks(&self) {
            if self.ice_stress <= 0.05 && !self.shattered {
                return;
            }
            let ctx = &self.ctx;
            let stress_view = if self.shattered { 1.0 } else { self.ice_stress };
            ctx.save();
            ctx.set_global_alpha(self.freeze_alpha.max(0.45));
            ctx.set_line_cap("round");
            for c in &self.edge_cracks {
                if !c.is_viewport_frac || stress_view < c.threshold {
                    continue;
                }
                ctx.set_stroke_style_str("rgba(232, 248, 255, 0.72)");
                ctx.set_line_width(c.width);
                ctx.begin_path();
                ctx.move_to(c.x1 * self.width, c.y1 * self.height);
                ctx.line_to(c.x2 * self.width, c.y2 * self.height);
                ctx.stroke();
            }
            ctx.restore();
        }

        fn draw_shards(&self) {
            if self.shards.is_empty() {
                return;
            }
            let ctx = &self.ctx;
            for s in &self.shards {
                ctx.save();
                let _ = ctx.translate(s.x, s.y);
                let _ = ctx.rotate(s.angle);
                ctx.set_global_alpha(s.melt.clamp(0.0, 0.94));

                // 3D thickness edge offset behind shard
                ctx.begin_path();
                for (pi, &(px, py)) in s.pts.iter().enumerate() {
                    if pi == 0 {
                        ctx.move_to(px + 2.5, py + 3.5);
                    } else {
                        ctx.line_to(px + 2.5, py + 3.5);
                    }
                }
                ctx.close_path();
                ctx.set_fill_style_str("rgba(105, 165, 195, 0.65)");
                ctx.fill();

                ctx.begin_path();
                for (pi, &(px, py)) in s.pts.iter().enumerate() {
                    if pi == 0 {
                        ctx.move_to(px, py);
                    } else {
                        ctx.line_to(px, py);
                    }
                }
                ctx.close_path();

                ctx.set_fill_style_str("rgba(232, 246, 255, 0.86)");
                ctx.fill();
                ctx.set_line_width(1.5);
                ctx.set_stroke_style_str("rgba(255, 255, 255, 0.96)");
                ctx.stroke();
                ctx.restore();
            }
        }

        fn draw_droplets(&self) {
            let ctx = &self.ctx;
            ctx.save();
            for d in &self.droplets {
                ctx.set_global_alpha((d.life * 1.1).clamp(0.0, 0.92));
                ctx.set_fill_style_str(if d.icy { "#f0f9ff" } else { "#d8f0ec" });
                ctx.begin_path();
                let _ = ctx.arc(d.x, d.y, d.r, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_snow(&self) {
            let ctx = &self.ctx;
            ctx.save();
            ctx.set_fill_style_str("#f8fafc");
            for s in &self.snow {
                ctx.set_global_alpha(s.alpha);
                ctx.begin_path();
                let _ = ctx.arc(s.x, s.y, s.r, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn destroy(&mut self) {
            if self.destroyed {
                return;
            }
            self.destroyed = true;
            if let Some(id) = self.raf_id.take() {
                let _ = self.window.cancel_animation_frame(id);
            }
            self.raf_slot.take();
            if let Some(cb) = self.resize_cb.take() {
                let _ = self
                    .window
                    .remove_event_listener_with_callback("resize", cb.as_ref().unchecked_ref());
            }
            if let Some(cb) = self.motion_cb.take() {
                let _ = self.window.remove_event_listener_with_callback(
                    "devicemotion",
                    cb.as_ref().unchecked_ref(),
                );
            }
            if let Some(cb) = self.orient_cb.take() {
                let _ = self.window.remove_event_listener_with_callback(
                    "deviceorientation",
                    cb.as_ref().unchecked_ref(),
                );
            }
        }
    }

    fn sample_water_y(water_y: &[f64], width: f64, x: f64) -> f64 {
        let frac = (x / width).clamp(0.0, 1.0);
        let pos = frac * ((SPRING_COLS - 1) as f64);
        let idx = (pos.floor() as usize).min(SPRING_COLS - 2);
        let t = pos - (idx as f64);
        water_y[idx] * (1.0 - t) + water_y[idx + 1] * t
    }

    fn sample_water_slope(water_y: &[f64], width: f64, x: f64) -> f64 {
        let span = (width / ((SPRING_COLS - 1) as f64)).max(6.0);
        let y1 = sample_water_y(water_y, width, (x - span).max(0.0));
        let y2 = sample_water_y(water_y, width, (x + span).min(width));
        (y2 - y1) / (span * 2.0)
    }

    #[derive(Clone)]
    pub struct EngineHandle(Rc<RefCell<SeaEngine>>);

    impl EngineHandle {
        pub fn mount(digits: [String; 3]) -> Option<Self> {
            let window = web_sys::window()?;
            let document = window.document()?;
            let canvas = document
                .get_element_by_id("lost-sea-canvas")?
                .dyn_into::<HtmlCanvasElement>()
                .ok()?;

            let engine = Rc::new(RefCell::new(SeaEngine::new(
                window.clone(),
                document,
                canvas,
                digits,
            )?));

            {
                let eng = Rc::clone(&engine);
                let cb = Closure::new(move |_e: Event| {
                    eng.borrow_mut().resize();
                });
                let _ =
                    window.add_event_listener_with_callback("resize", cb.as_ref().unchecked_ref());
                engine.borrow_mut().resize_cb = Some(cb);
            }

            {
                let eng = Rc::clone(&engine);
                let cb = Closure::new(move |e: Event| {
                    let Ok(dm) = e.dyn_into::<DeviceMotionEvent>() else {
                        return;
                    };
                    let acc = dm
                        .acceleration()
                        .or_else(|| dm.acceleration_including_gravity());
                    let Some(acc) = acc else {
                        return;
                    };
                    let ax = acc.x().unwrap_or(0.0);
                    let ay = acc.y().unwrap_or(0.0);
                    let mut guard = eng.borrow_mut();
                    if !guard.has_acc_sample {
                        guard.last_acc_x = ax;
                        guard.last_acc_y = ay;
                        guard.has_acc_sample = true;
                        return;
                    }
                    let jx = ax - guard.last_acc_x;
                    let jy = ay - guard.last_acc_y;
                    guard.last_acc_x = ax;
                    guard.last_acc_y = ay;
                    let mag = (jx * jx + jy * jy).sqrt();
                    if mag > 6.0 {
                        guard.trigger_shake(
                            (jx * 34.0).clamp(-440.0, 440.0),
                            (jy * 28.0).clamp(-320.0, 320.0),
                        );
                    }
                });
                let _ = window
                    .add_event_listener_with_callback("devicemotion", cb.as_ref().unchecked_ref());
                engine.borrow_mut().motion_cb = Some(cb);
            }

            {
                let eng = Rc::clone(&engine);
                let cb = Closure::new(move |e: Event| {
                    let Ok(orient) = e.dyn_into::<DeviceOrientationEvent>() else {
                        return;
                    };
                    if let Some(gamma) = orient.gamma() {
                        eng.borrow_mut().target_tilt_x = (gamma / 40.0).clamp(-0.6, 0.6);
                    }
                });
                let _ = window.add_event_listener_with_callback(
                    "deviceorientation",
                    cb.as_ref().unchecked_ref(),
                );
                engine.borrow_mut().orient_cb = Some(cb);
            }

            let slot: RafSlot = Rc::new(RefCell::new(None));
            let slot_clone = Rc::clone(&slot);
            let eng_loop = Rc::clone(&engine);
            let win_loop = window.clone();
            *slot.borrow_mut() = Some(Closure::new(move |ts_ms: f64| {
                let keep_going = {
                    let mut guard = eng_loop.borrow_mut();
                    if guard.destroyed {
                        false
                    } else {
                        guard.step_and_render(ts_ms);
                        true
                    }
                };
                if keep_going {
                    if let Some(ref f) = *slot_clone.borrow() {
                        if let Ok(id) = win_loop.request_animation_frame(f.as_ref().unchecked_ref())
                        {
                            eng_loop.borrow_mut().raf_id = Some(id);
                        }
                    }
                } else {
                    slot_clone.borrow_mut().take();
                }
            }));

            let first_id = slot.borrow().as_ref().and_then(|f| {
                window
                    .request_animation_frame(f.as_ref().unchecked_ref())
                    .ok()
            });
            {
                let mut guard = engine.borrow_mut();
                guard.raf_id = first_id;
                guard.raf_slot = Some(slot);
            }

            Some(Self(engine))
        }

        pub fn set_winter(&self, on: bool) {
            self.0.borrow_mut().set_winter(on);
        }

        pub fn set_sound(&self, on: bool) {
            self.0.borrow_mut().set_sound(on);
        }

        pub fn shake(&self) {
            let mut guard = self.0.borrow_mut();
            let dir = if guard.time.sin() >= 0.0 {
                340.0
            } else {
                -340.0
            };
            guard.trigger_shake(dir, 280.0);
        }

        pub fn reset_ice(&self) {
            self.0.borrow_mut().reset_ice();
        }

        pub fn pointer_down(&self, x: f64, y: f64) {
            self.0.borrow_mut().pointer_down(x, y);
        }

        pub fn pointer_move(&self, x: f64, y: f64, held: bool) {
            self.0.borrow_mut().pointer_move(x, y, held);
        }

        pub fn pointer_up(&self) {
            self.0.borrow_mut().pointer_up();
        }

        pub fn set_digits(&self, digits: [String; 3]) {
            self.0.borrow_mut().set_digits(digits);
        }

        pub fn destroy(&self) {
            self.0.borrow_mut().destroy();
        }
    }

    pub fn request_motion_permission(mut tilt_label: Signal<String>) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let is_secure = Reflect::get(&window, &JsValue::from_str("isSecureContext"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let ctor = Reflect::get(&js_sys::global(), &JsValue::from_str("DeviceMotionEvent"))
            .unwrap_or(JsValue::UNDEFINED);
        let req_fn = Reflect::get(&ctor, &JsValue::from_str("requestPermission"))
            .ok()
            .and_then(|v| v.dyn_into::<Function>().ok());

        if let Some(f) = req_fn {
            if let Ok(val) = f.call0(&ctor) {
                if let Ok(promise) = val.dyn_into::<Promise>() {
                    spawn_local(async move {
                        let res = JsFuture::from(promise).await;
                        let granted = res
                            .ok()
                            .and_then(|v| v.as_string())
                            .map(|s| s == "granted")
                            .unwrap_or(false);
                        tilt_label.set(if granted {
                            "Motion On".to_string()
                        } else if !is_secure {
                            "Needs HTTPS".to_string()
                        } else {
                            "Blocked".to_string()
                        });
                    });
                    return;
                }
            }
        }

        tilt_label.set(if !is_secure {
            "Needs HTTPS".to_string()
        } else {
            "Tilt Ready".to_string()
        });
    }
}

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
