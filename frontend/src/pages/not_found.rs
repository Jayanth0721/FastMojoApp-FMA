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

    const SPRING_COLS: usize = 96;
    const WATER_SURFACE_RATIO: f64 = 0.35; // Water occupies lower 65% of the scene
    const DT_MIN: f64 = 0.001;
    const DT_MAX: f64 = 0.033;

    type RafSlot = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

    /// Fast self-contained PRNG for procedural splashes, snow, cracks, and shards.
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

    struct Fish {
        x: f64,
        y_frac: f64,
        dir: f64,
        speed: f64,
        scale: f64,
        phase: f64,
        body_color: &'static str,
        fin_color: &'static str,
        flee_boost: f64,
    }

    struct Crab {
        x: f64,
        dir: f64,
        speed: f64,
        phase: f64,
        scurry: f64,
    }

    struct CrackSegment {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        threshold: f64,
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

    /// Synthesizes ocean splash & crystal ice crack tones cleanly without external audio assets.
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
                220.0 + clamped * 160.0,
                95.0,
                0.18,
                0.045 * clamped,
            );
            self.tone(
                OscillatorType::Triangle,
                480.0 + clamped * 220.0,
                190.0,
                0.11,
                0.02 * clamped,
            );
        }

        fn play_crack(&mut self, shatter: bool, now_ms: f64) {
            if !self.enabled || (!shatter && now_ms - self.last_crack_ms < 100.0) {
                return;
            }
            self.last_crack_ms = now_ms;
            self.ensure_ready();
            if shatter {
                self.tone(OscillatorType::Triangle, 1420.0, 260.0, 0.28, 0.09);
                self.tone(OscillatorType::Sine, 2050.0, 420.0, 0.22, 0.06);
                self.tone(OscillatorType::Triangle, 680.0, 140.0, 0.34, 0.07);
            } else {
                self.tone(OscillatorType::Triangle, 1180.0, 520.0, 0.09, 0.045);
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
        drag_idx: Option<usize>,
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

        // Winter frost, crack & rigid-body shard state
        winter: bool,
        freeze_alpha: f64,
        ice_stress: f64,
        shattered: bool,
        cracks: Vec<CrackSegment>,
        shards: Vec<IceShard>,

        rng: Rng,
        audio: AudioSynth,

        // Owned RAF & window listeners cleaned up cleanly on unmount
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

            let bubbles = (0..26)
                .map(|_| Bubble {
                    x: rng.range(20.0, 1200.0),
                    y: rng.range(240.0, 760.0),
                    r: rng.range(1.8, 5.2),
                    vy: rng.range(18.0, 44.0),
                    wobble: rng.range(0.0, TAU),
                })
                .collect();

            let snow = (0..58)
                .map(|_| Snowflake {
                    x: rng.range(0.0, 1400.0),
                    y: rng.range(0.0, 800.0),
                    vy: rng.range(22.0, 56.0),
                    vx: rng.range(-12.0, 12.0),
                    r: rng.range(1.2, 3.3),
                    alpha: rng.range(0.35, 0.85),
                })
                .collect();

            let fish = vec![
                Fish {
                    x: 160.0,
                    y_frac: 0.56,
                    dir: 1.0,
                    speed: 52.0,
                    scale: 1.0,
                    phase: 0.2,
                    body_color: "#fb7185",
                    fin_color: "#fda4af",
                    flee_boost: 0.0,
                },
                Fish {
                    x: 420.0,
                    y_frac: 0.72,
                    dir: -1.0,
                    speed: 62.0,
                    scale: 0.85,
                    phase: 2.1,
                    body_color: "#38bdf8",
                    fin_color: "#bae6fd",
                    flee_boost: 0.0,
                },
                Fish {
                    x: 680.0,
                    y_frac: 0.64,
                    dir: 1.0,
                    speed: 46.0,
                    scale: 0.92,
                    phase: 4.3,
                    body_color: "#fbbf24",
                    fin_color: "#fde68a",
                    flee_boost: 0.0,
                },
            ];

            let mut eng = Self {
                window,
                canvas,
                ctx,
                buoy_el,
                frost_el,
                status_el,
                width: 960.0,
                height: 600.0,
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
                water_y: vec![210.0; SPRING_COLS],
                water_vy: vec![0.0; SPRING_COLS],
                bodies: Vec::new(),
                drag_idx: None,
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
                    x: 240.0,
                    dir: 1.0,
                    speed: 28.0,
                    phase: 0.0,
                    scurry: 0.0,
                },
                winter: false,
                freeze_alpha: 0.0,
                ice_stress: 0.0,
                shattered: false,
                cracks: Vec::new(),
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
            Some(eng)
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
            for body in &mut self.bodies {
                body.radius = (w.min(h) * 0.088).clamp(30.0, 56.0);
                body.x = body.x.clamp(body.radius + 14.0, w - body.radius - 14.0);
            }
        }

        fn spawn_bodies(&mut self, digits: [String; 3]) {
            let [d0, d1, d2] = digits;
            let r = (self.width.min(self.height) * 0.088).clamp(30.0, 56.0);
            let gap = (self.width * 0.19).min(126.0);
            let cx = self.width * 0.5;
            let wy = self.height * WATER_SURFACE_RATIO - 16.0;
            self.bodies = vec![
                FloatBody {
                    label: d0,
                    x: cx - gap,
                    y: wy - 20.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: -0.06,
                    omega: 0.0,
                    radius: r,
                    density: 0.56,
                },
                FloatBody {
                    label: d1,
                    x: cx,
                    y: wy - 28.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: 0.02,
                    omega: 0.0,
                    radius: r,
                    density: 0.54,
                },
                FloatBody {
                    label: d2,
                    x: cx + gap,
                    y: wy - 18.0,
                    vx: 0.0,
                    vy: 0.0,
                    angle: 0.06,
                    omega: 0.0,
                    radius: r,
                    density: 0.56,
                },
            ];
        }

        fn set_digits(&mut self, digits: [String; 3]) {
            for (b, lbl) in self.bodies.iter_mut().zip(digits.into_iter()) {
                b.label = lbl;
            }
        }

        fn base_water_y_at(&self, col_frac: f64) -> f64 {
            let base = self.height * WATER_SURFACE_RATIO;
            let tilt_offset = self.tilt_x * (col_frac - 0.5) * self.height * 0.24;
            let swell = (col_frac * 5.4 + self.time * 1.45).sin() * 4.5
                + (col_frac * 10.5 - self.time * 2.1).cos() * 2.2;
            base + tilt_offset
                + (if self.winter && !self.shattered {
                    swell * 0.15
                } else {
                    swell
                })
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
                .clamp(1.0, (SPRING_COLS - 2) as f64) as usize;
            let damp = if self.winter && !self.shattered {
                0.14
            } else {
                1.0
            };
            self.water_vy[col] += impulse * damp;
            self.water_vy[col - 1] += impulse * 0.55 * damp;
            self.water_vy[col + 1] += impulse * 0.55 * damp;

            let wy = self.water_y[col];
            for _ in 0..drops {
                self.droplets.push(Droplet {
                    x: x + self.rng.range(-18.0, 18.0),
                    y: wy - 4.0,
                    vx: self.rng.range(-125.0, 125.0),
                    vy: -self.rng.range(70.0, 220.0) * (0.4 + impulse.abs() / 560.0).min(1.5),
                    r: self.rng.range(1.6, 3.8),
                    life: self.rng.range(0.55, 1.05),
                    icy: self.winter && !self.shattered,
                });
            }
            if impulse.abs() > 140.0 {
                self.audio
                    .play_splash(impulse.abs() / 360.0, js_sys::Date::now());
            }
        }

        fn trigger_shake(&mut self, lateral_strength: f64, vertical_strength: f64) {
            // Asymmetric slosh impulse across columns
            let n = SPRING_COLS;
            let sign = if lateral_strength >= 0.0 { 1.0 } else { -1.0 };
            for i in 1..(n - 1) {
                let norm = ((i as f64) / ((n - 1) as f64)) - 0.5;
                self.water_vy[i] += (norm * lateral_strength * 2.1
                    + sign * vertical_strength * 0.45)
                    * if self.winter && !self.shattered {
                        0.16
                    } else {
                        1.0
                    };
            }

            let bx = lateral_strength * 0.72;
            let by = -vertical_strength.abs() * 0.45;
            for b in &mut self.bodies {
                b.vx += bx;
                b.vy += by;
                b.omega += (bx * 0.008).clamp(-1.8, 1.8);
            }

            for _ in 0..8 {
                let x = self.rng.range(self.width * 0.12, self.width * 0.88);
                let col = ((x / self.width) * ((n - 1) as f64)) as usize;
                self.droplets.push(Droplet {
                    x,
                    y: self.water_y[col.min(n - 1)] - 6.0,
                    vx: self.rng.range(-140.0, 140.0) + bx * 0.4,
                    vy: -self.rng.range(90.0, 230.0),
                    r: self.rng.range(1.8, 3.6),
                    life: self.rng.range(0.5, 0.95),
                    icy: self.winter,
                });
            }

            if self.winter && !self.shattered {
                let hit_x = self.rng.range(self.width * 0.2, self.width * 0.8);
                self.apply_ice_stress(hit_x, 0.28);
            } else {
                self.audio.play_splash(0.95, js_sys::Date::now());
            }
        }

        fn apply_ice_stress(&mut self, impact_x: f64, delta: f64) {
            if !self.winter || self.shattered {
                return;
            }
            self.ice_stress = (self.ice_stress + delta).clamp(0.0, 1.0);

            // Spawn procedural jagged fracture rays around the impact point
            let surface_y = self.water_y_at_x(impact_x);
            let branch_count = 3 + (self.rng.next_u64() % 3) as usize;
            let base_thresh = (self.ice_stress - delta * 0.7).max(0.02);
            for _ in 0..branch_count {
                let angle = self.rng.range(-PI * 0.85, PI * 0.85);
                let len = self.rng.range(24.0, 88.0);
                let mid_x = impact_x + angle.cos() * len * 0.5 + self.rng.range(-8.0, 8.0);
                let mid_y =
                    surface_y + (angle.sin() * 14.0).clamp(-10.0, 24.0) + self.rng.range(-4.0, 4.0);
                let end_x = mid_x + angle.cos() * len * 0.55 + self.rng.range(-10.0, 10.0);
                let end_y = mid_y + (angle.sin() * 16.0).clamp(-12.0, 28.0);
                self.cracks.push(CrackSegment {
                    x1: impact_x,
                    y1: surface_y,
                    x2: mid_x,
                    y2: mid_y,
                    threshold: base_thresh,
                });
                self.cracks.push(CrackSegment {
                    x1: mid_x,
                    y1: mid_y,
                    x2: end_x,
                    y2: end_y,
                    threshold: (base_thresh + 0.08).min(0.96),
                });
            }

            // Frost chip sparks
            for _ in 0..5 {
                self.droplets.push(Droplet {
                    x: impact_x + self.rng.range(-12.0, 12.0),
                    y: surface_y - 2.0,
                    vx: self.rng.range(-90.0, 90.0),
                    vy: -self.rng.range(60.0, 150.0),
                    r: self.rng.range(1.5, 3.0),
                    life: 0.65,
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

            // Generate rigid-body polygon ice shards across the surface width
            let count = 14usize;
            let seg_w = self.width / (count as f64);
            for i in 0..count {
                let sx = (i as f64 + 0.5) * seg_w + self.rng.range(-10.0, 10.0);
                let sy = self.water_y_at_x(sx);
                let half_w = seg_w * self.rng.range(0.36, 0.56);
                let half_h = self.rng.range(8.0, 15.0);
                let pts = vec![
                    (-half_w, -half_h * self.rng.range(0.6, 1.1)),
                    (half_w * 0.4, -half_h * self.rng.range(0.8, 1.2)),
                    (half_w, half_h * self.rng.range(0.5, 1.0)),
                    (-half_w * 0.35, half_h * self.rng.range(0.8, 1.2)),
                ];
                let dir_from_impact = if sx >= center_x { 1.0 } else { -1.0 };
                self.shards.push(IceShard {
                    x: sx,
                    y: sy,
                    vx: dir_from_impact * self.rng.range(35.0, 130.0) + self.rng.range(-30.0, 30.0),
                    vy: -self.rng.range(55.0, 195.0),
                    angle: self.rng.range(-0.35, 0.35),
                    omega: self.rng.range(-3.8, 3.8),
                    pts,
                    melt: 1.0,
                    density: self.rng.range(0.62, 0.78),
                });
            }

            // Blast wave impulse into newly liquid water
            for i in 1..(SPRING_COLS - 1) {
                let x = ((i as f64) / ((SPRING_COLS - 1) as f64)) * self.width;
                let dist = ((x - center_x).abs() / self.width).clamp(0.0, 1.0);
                self.water_vy[i] += 360.0 * (1.0 - dist * 0.65);
            }
            for _ in 0..24 {
                let sx = center_x + self.rng.range(-self.width * 0.35, self.width * 0.35);
                let sy = self.water_y_at_x(sx.clamp(0.0, self.width));
                self.droplets.push(Droplet {
                    x: sx,
                    y: sy - 4.0,
                    vx: self.rng.range(-220.0, 220.0),
                    vy: -self.rng.range(120.0, 310.0),
                    r: self.rng.range(2.0, 4.5),
                    life: self.rng.range(0.6, 1.15),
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
            for vy in &mut self.water_vy {
                *vy *= 0.15;
            }
            self.audio.play_crack(false, js_sys::Date::now());
        }

        pub fn set_sound(&mut self, on: bool) {
            self.audio.enabled = on;
            if on {
                self.audio.ensure_ready();
                self.audio.play_splash(0.65, js_sys::Date::now());
            }
        }

        pub fn pointer_down(&mut self, x: f64, y: f64) {
            self.pointer_x = x;
            self.pointer_y = y;
            self.pointer_active = true;
            self.pointer_down_flag = true;
            self.drag_vx = 0.0;
            self.drag_vy = 0.0;

            // Check if grabbing one of the floating 4 / 0 / 4 numerals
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

            let wy = self.water_y_at_x(x);
            if self.winter && !self.shattered && y >= wy - 36.0 {
                self.apply_ice_stress(x, 0.34);
            } else {
                self.splash(x, 340.0, 10);
            }
        }

        pub fn pointer_move(&mut self, x: f64, y: f64, buttons_held: bool) {
            let dx = x - self.pointer_x;
            let dy = y - self.pointer_y;
            self.pointer_x = x;
            self.pointer_y = y;

            if buttons_held || self.pointer_down_flag {
                self.pointer_active = true;
                self.drag_vx = (dx * 42.0).clamp(-760.0, 760.0);
                self.drag_vy = (dy * 42.0).clamp(-760.0, 760.0);

                if let Some(idx) = self.drag_idx {
                    if let Some(b) = self.bodies.get_mut(idx) {
                        b.x = x.clamp(b.radius + 10.0, self.width - b.radius - 10.0);
                        b.y = y.clamp(b.radius + 10.0, self.height - b.radius - 26.0);
                        b.vx = self.drag_vx;
                        b.vy = self.drag_vy;
                    }
                    return;
                }

                let wy = self.water_y_at_x(x);
                if (y - wy).abs() < 68.0 && (dx.abs() + dy.abs()) > 3.0 {
                    if self.winter && !self.shattered {
                        if (dx.abs() + dy.abs()) > 16.0 {
                            self.apply_ice_stress(x, 0.08);
                        }
                    } else {
                        self.splash(x, (dy * 12.0 + dx.abs() * 5.0).clamp(-220.0, 240.0), 2);
                    }
                }
            }
        }

        pub fn pointer_up(&mut self) {
            if let Some(idx) = self.drag_idx.take() {
                if let Some(b) = self.bodies.get_mut(idx) {
                    b.vx = self.drag_vx;
                    b.vy = self.drag_vy;
                    b.omega = (self.drag_vx * 0.008).clamp(-3.0, 3.0);
                }
                self.audio.play_splash(0.8, js_sys::Date::now());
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
            if dx.abs() > 360.0 || dy.abs() > 360.0 {
                return;
            }

            let vx = dx / dt;
            let vy = dy / dt;
            let ax = (vx - self.last_win_vx) / dt;
            let ay = (vy - self.last_win_vy) / dt;
            self.last_win_vx = vx;
            self.last_win_vy = vy;

            let move_speed = (dx * dx + dy * dy).sqrt();
            if move_speed > 2.2 {
                let lat = (-dx * 14.0 - ax * 0.035).clamp(-320.0, 320.0);
                let vert = (-dy * 8.0 - ay * 0.025).clamp(-210.0, 210.0);

                for i in 1..(SPRING_COLS - 1) {
                    let norm = ((i as f64) / ((SPRING_COLS - 1) as f64)) - 0.5;
                    let scale = if self.winter && !self.shattered {
                        0.14
                    } else {
                        1.0
                    };
                    self.water_vy[i] += (norm * lat + vert * 0.28) * scale * dt * 22.0;
                }
                for (bi, b) in self.bodies.iter_mut().enumerate() {
                    if self.drag_idx != Some(bi) {
                        b.vx += (-dx * 5.2).clamp(-180.0, 180.0);
                        b.vy += (-dy * 3.8).clamp(-140.0, 140.0);
                    }
                }
                if self.winter && !self.shattered && move_speed > 10.5 {
                    let hit_x = self.rng.range(self.width * 0.18, self.width * 0.82);
                    self.apply_ice_stress(hit_x, (move_speed * 0.011).clamp(0.05, 0.24));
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
            self.freeze_alpha += (target_freeze - self.freeze_alpha) * (1.0 - (-5.0 * dt).exp());

            // 1. Sub-stepped 1D spring-damper wave integration
            let n = SPRING_COLS;
            let sub_dt = dt * 0.5;
            let stiffness = if self.winter && !self.shattered {
                240.0
            } else {
                112.0
            };
            let damping = if self.winter && !self.shattered {
                7.5
            } else {
                2.1
            };
            let spread = if self.winter && !self.shattered {
                0.10
            } else {
                0.24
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

            // 2. Buoyant "4", "0", "4" rigid bodies
            let gravity = 760.0;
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
                if self.winter && !self.shattered && by + r * 0.45 >= local_y {
                    // Rest lightly on the frozen crust
                    body.y = body.y.min(local_y - r * 0.18);
                    body.vy = body.vy.min(0.0);
                    body.vx *= (1.0 - 4.2 * dt).max(0.0);
                    body.vx += self.tilt_x * 160.0 * dt;
                    body.angle += (slope * 0.35 - body.angle) * (6.0 * dt).min(1.0);
                } else {
                    let prev_submerged = (by + r - local_y) / (r * 2.0);
                    let submerged = prev_submerged.clamp(0.0, 1.0);
                    let buoy_force = (submerged / density) * gravity;
                    body.vy += (gravity - buoy_force) * dt;
                    body.vx += self.tilt_x * 260.0 * dt;

                    let lin_damp = if submerged > 0.0 { 2.8 } else { 0.35 };
                    body.vx *= (1.0 - lin_damp * dt).max(0.0);
                    body.vy *= (1.0 - lin_damp * dt).max(0.0);

                    let prev_vy = body.vy;
                    body.x += body.vx * dt;
                    body.y += body.vy * dt;

                    let target_ang = slope * 0.68;
                    body.omega += (target_ang - body.angle) * 9.0 * dt;
                    body.omega *= (1.0 - 4.0 * dt).max(0.0);
                    body.angle = (body.angle + body.omega * dt).clamp(-0.65, 0.65);

                    // Splash wave when entering surface rapidly
                    if prev_submerged < 0.08
                        && ((body.y + r - local_y) / (r * 2.0)) >= 0.08
                        && prev_vy > 110.0
                    {
                        let impact_x = body.x;
                        let impulse = (prev_vy * 0.65).min(380.0);
                        self.splash(impact_x, impulse, 7);
                    }
                }

                // Arena bounds
                let min_x = self.bodies[i].radius + 14.0;
                let max_x = self.width - self.bodies[i].radius - 14.0;
                if self.bodies[i].x < min_x {
                    self.bodies[i].x = min_x;
                    self.bodies[i].vx = self.bodies[i].vx.abs() * 0.55;
                } else if self.bodies[i].x > max_x {
                    self.bodies[i].x = max_x;
                    self.bodies[i].vx = -self.bodies[i].vx.abs() * 0.55;
                }
                let max_y = self.height - self.bodies[i].radius - 24.0;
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
                    let min_dist = (self.bodies[i].radius + self.bodies[j].radius) * 0.96;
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

            // 3. Autonomous marine life (fish fleeing pointer & crab walking seabed)
            let w = self.width;
            let h = self.height;
            let px = self.pointer_x;
            let py = self.pointer_y;
            let active_ptr = self.pointer_active;
            for f in &mut self.fish {
                let fy = h * f.y_frac + (self.time * 1.8 + f.phase).sin() * 10.0;
                let d_ptr = ((f.x - px).powi(2) + (fy - py).powi(2)).sqrt();
                if d_ptr < 135.0 {
                    f.dir = if f.x >= px { 1.0 } else { -1.0 };
                    f.flee_boost = if active_ptr { 190.0 } else { 115.0 };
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

            let crab_y = h - 18.0;
            let d_crab = ((self.crab.x - px).powi(2) + (crab_y - py).powi(2)).sqrt();
            if d_crab < 95.0 {
                self.crab.dir = if self.crab.x >= px { 1.0 } else { -1.0 };
                self.crab.scurry = 95.0;
            } else {
                self.crab.scurry *= (1.0 - 2.4 * dt).max(0.0);
            }
            self.crab.phase += dt * (7.0 + self.crab.scurry * 0.12);
            self.crab.x += self.crab.dir * (self.crab.speed + self.crab.scurry) * dt;
            if self.crab.x > w - 36.0 {
                self.crab.x = w - 36.0;
                self.crab.dir = -1.0;
            } else if self.crab.x < 36.0 {
                self.crab.x = 36.0;
                self.crab.dir = 1.0;
            }

            // 4. Bubbles, splash droplets, snowfall & shattered ice shards (disjoint field borrows)
            let water_y_slice = &self.water_y;
            let rng = &mut self.rng;
            for b in &mut self.bubbles {
                b.y -= b.vy * dt;
                b.wobble += dt * 3.0;
                b.x += b.wobble.sin() * 14.0 * dt;
                if b.y < sample_water_y(water_y_slice, w, b.x) + 6.0 {
                    b.y = h - rng.range(16.0, 40.0);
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
                    s.x += (s.vx + (time_now * 1.4 + s.y * 0.02).sin() * 16.0) * dt;
                    if s.y > h * 0.42 {
                        s.y = -8.0;
                        s.x = rng.range(0.0, w);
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
                    let depth = ((shard.y + 8.0 - wy) / 22.0).clamp(0.0, 1.0);
                    let buoy = (depth / shard.density) * gravity;
                    shard.vy += (gravity - buoy) * dt;
                    let damp = if depth > 0.0 { 3.1 } else { 0.25 };
                    shard.vx *= (1.0 - damp * dt).max(0.0);
                    shard.vy *= (1.0 - damp * dt).max(0.0);
                    shard.x += shard.vx * dt;
                    shard.y += shard.vy * dt;
                    shard.omega += (slope * 0.7 - shard.angle) * 4.0 * dt;
                    shard.omega *= (1.0 - 3.5 * dt).max(0.0);
                    shard.angle += shard.omega * dt;
                    shard.melt -= dt * 0.095;
                }
                self.shards.retain(|s| s.melt > 0.02);
            }

            // 5. Sync HTML overlay frost, buoyant CTA buoy, and ice stress indicator
            self.sync_dom_overlays();
            self.render_scene();
        }

        fn sync_dom_overlays(&mut self) {
            if let Some(ref buoy) = self.buoy_el {
                let cx = self.width * 0.5;
                let wy = self.water_y_at_x(cx);
                let slope = self.water_slope_at_x(cx);
                let tilt_deg = (slope * 18.0).clamp(-9.0, 9.0);
                // Keep buoy comfortably near the top crest of the lower 65% ocean
                let buoy_top = (wy - 34.0).clamp(92.0, self.height - 96.0);
                let tf = format!("translate(-50%, {buoy_top:.1}px) rotate({tilt_deg:.2}deg)");
                let style = buoy.style();
                let _ = style.set_property("transform", &tf);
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
                    format!("Cracking ice {pct}%")
                } else {
                    "Frozen surface · tap or shake to shatter".to_string()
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

            // Sky backdrop
            let sky = ctx.create_linear_gradient(0.0, 0.0, 0.0, h * WATER_SURFACE_RATIO + 40.0);
            if self.winter {
                let _ = sky.add_color_stop(0.0, "#05101e");
                let _ = sky.add_color_stop(0.65, "#0e2948");
                let _ = sky.add_color_stop(1.0, "#19436b");
            } else {
                let _ = sky.add_color_stop(0.0, "#040b18");
                let _ = sky.add_color_stop(0.65, "#0a1c36");
                let _ = sky.add_color_stop(1.0, "#102e54");
            }
            ctx.set_fill_style_canvas_gradient(&sky);
            ctx.fill_rect(0.0, 0.0, w, h);

            // Distant moonlight / aurora horizon halo
            let moon_x = w * 0.72;
            let moon_y = h * 0.16;
            ctx.save();
            ctx.set_global_alpha(if self.winter { 0.24 } else { 0.16 });
            ctx.set_fill_style_str(if self.winter { "#bae6fd" } else { "#7dd3fc" });
            ctx.begin_path();
            let _ = ctx.arc(moon_x, moon_y, 64.0, 0.0, TAU);
            ctx.fill();
            ctx.set_global_alpha(0.55);
            ctx.set_fill_style_str("#e0f2fe");
            ctx.begin_path();
            let _ = ctx.arc(moon_x, moon_y, 20.0, 0.0, TAU);
            ctx.fill();
            ctx.restore();

            // Volumetric underwater background depth
            self.draw_back_wave();
            self.draw_god_rays();

            // Underwater botanical kelp & seabed creatures behind front wave film
            self.draw_kelp();
            self.draw_fish();
            self.draw_crab();

            // Buoyant 2.5D "4 0 4" numerals sitting right at the waterline
            self.draw_bodies();

            // Translucent front ocean volume, caustics, bubbles, winter ice / shards & splashes
            self.draw_front_wave();
            self.draw_seabed();
            self.draw_bubbles();

            if self.winter && !self.shattered && self.freeze_alpha > 0.03 {
                self.draw_ice_crust();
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
                let phase = (x * 0.015 - self.time * 1.9).sin() * 5.0;
                let y = self.water_y[i] - 9.0 + phase;
                ctx.line_to(x, y);
            }
            ctx.line_to(self.width, h);
            ctx.close_path();

            let grad = ctx.create_linear_gradient(0.0, h * 0.28, 0.0, h);
            if self.winter {
                let _ = grad.add_color_stop(0.0, "rgba(30, 88, 138, 0.52)");
                let _ = grad.add_color_stop(1.0, "rgba(7, 25, 50, 0.94)");
            } else {
                let _ = grad.add_color_stop(0.0, "rgba(14, 94, 152, 0.48)");
                let _ = grad.add_color_stop(1.0, "rgba(4, 21, 44, 0.94)");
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
            for i in 0..5 {
                let fi = i as f64;
                let top_x = w * (0.14 + fi * 0.18) + (self.time * 0.45 + fi).sin() * 24.0;
                let top_y = self.water_y_at_x(top_x);
                let bot_x = top_x + 75.0 + (self.time * 0.35 + fi * 0.7).cos() * 28.0;
                let half_top = 18.0 + fi * 4.0;
                let half_bot = 68.0 + fi * 11.0;

                let ray = ctx.create_linear_gradient(top_x, top_y, bot_x, h * 0.95);
                if self.winter {
                    let _ = ray.add_color_stop(0.0, "rgba(186, 230, 253, 0.14)");
                } else {
                    let _ = ray.add_color_stop(0.0, "rgba(125, 211, 252, 0.18)");
                }
                let _ = ray.add_color_stop(0.75, "rgba(56, 189, 248, 0.05)");
                let _ = ray.add_color_stop(1.0, "rgba(14, 165, 233, 0.0)");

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
            let anchors = [0.09, 0.17, 0.81, 0.88, 0.94];
            ctx.save();
            ctx.set_line_cap("round");
            for (idx, frac) in anchors.iter().enumerate() {
                let x0 = self.width * *frac;
                let sway = (self.time * 1.45 + (idx as f64) * 1.3).sin() * 16.0;
                let kelp_h = 84.0 + ((idx % 3) as f64) * 28.0;
                let y0 = h - 14.0;
                let y_mid = y0 - kelp_h * 0.55;
                let y_top = y0 - kelp_h;

                ctx.set_stroke_style_str(if self.winter {
                    "rgba(45, 212, 191, 0.34)"
                } else {
                    "rgba(20, 184, 166, 0.44)"
                });
                ctx.set_line_width(7.0);
                ctx.begin_path();
                ctx.move_to(x0, y0);
                ctx.quadratic_curve_to(x0 + sway * 0.55, y_mid, x0 + sway, y_top);
                ctx.stroke();
            }
            ctx.restore();
        }

        fn draw_fish(&self) {
            let ctx = &self.ctx;
            let h = self.height;
            for f in &self.fish {
                let y = h * f.y_frac + (self.time * 1.8 + f.phase).sin() * 10.0;
                let wag = (self.time * (7.5 + f.flee_boost * 0.08) + f.phase).sin() * 0.32;
                ctx.save();
                let _ = ctx.translate(f.x, y);
                let _ = ctx.scale(f.dir * f.scale, f.scale);

                // Tail fin
                ctx.save();
                let _ = ctx.translate(-15.0, 0.0);
                let _ = ctx.rotate(wag);
                ctx.set_fill_style_str(f.fin_color);
                ctx.begin_path();
                ctx.move_to(0.0, 0.0);
                ctx.line_to(-12.0, -8.5);
                ctx.line_to(-12.0, 8.5);
                ctx.close_path();
                ctx.fill();
                ctx.restore();

                // Dorsal fin
                ctx.set_fill_style_str(f.fin_color);
                ctx.begin_path();
                ctx.move_to(-4.0, -7.0);
                ctx.line_to(3.0, -14.0);
                ctx.line_to(7.0, -6.5);
                ctx.close_path();
                ctx.fill();

                // Main body
                ctx.set_fill_style_str(f.body_color);
                ctx.begin_path();
                let _ = ctx.ellipse(0.0, 0.0, 17.0, 9.5, 0.0, 0.0, TAU);
                ctx.fill();

                // Eye
                ctx.set_fill_style_str("#ffffff");
                ctx.begin_path();
                let _ = ctx.arc(9.5, -2.0, 2.7, 0.0, TAU);
                ctx.fill();
                ctx.set_fill_style_str("#0f172a");
                ctx.begin_path();
                let _ = ctx.arc(10.3, -2.0, 1.3, 0.0, TAU);
                ctx.fill();
                ctx.restore();
            }
        }

        fn draw_crab(&self) {
            let ctx = &self.ctx;
            let x = self.crab.x;
            let y = self.height - 19.0;
            let leg_swing = self.crab.phase.sin() * 3.5;

            ctx.save();
            let _ = ctx.translate(x, y);

            // Legs
            ctx.set_stroke_style_str("#dc2626");
            ctx.set_line_width(2.4);
            ctx.set_line_cap("round");
            for side in [-1.0_f64, 1.0_f64] {
                for l in 0..3 {
                    let fl = l as f64;
                    let sx = side * (7.0 + fl * 4.2);
                    let stride = if l % 2 == 0 { leg_swing } else { -leg_swing };
                    ctx.begin_path();
                    ctx.move_to(sx, 2.0);
                    ctx.line_to(sx + side * 6.0, 7.0 + stride * 0.4);
                    ctx.line_to(sx + side * 9.0, 11.0 + stride * 0.7);
                    ctx.stroke();
                }
            }

            // Claws
            let pinch = (self.time * 4.0).sin().abs() * 3.0;
            for side in [-1.0_f64, 1.0_f64] {
                ctx.set_stroke_style_str("#ef4444");
                ctx.set_line_width(2.8);
                ctx.begin_path();
                ctx.move_to(side * 10.0, -3.0);
                ctx.line_to(side * 17.0, -10.0 - pinch * 0.4);
                ctx.stroke();

                ctx.set_fill_style_str("#f87171");
                ctx.begin_path();
                let _ = ctx.arc(side * 18.0, -11.5 - pinch * 0.4, 4.2, 0.0, TAU);
                ctx.fill();
            }

            // Carapace shell
            ctx.set_fill_style_str("#ef4444");
            ctx.begin_path();
            let _ = ctx.ellipse(0.0, 0.0, 13.5, 8.2, 0.0, 0.0, TAU);
            ctx.fill();

            // Eyestalks
            for side in [-1.0_f64, 1.0_f64] {
                ctx.set_fill_style_str("#ffffff");
                ctx.begin_path();
                let _ = ctx.arc(side * 4.6, -8.5, 2.4, 0.0, TAU);
                ctx.fill();
                ctx.set_fill_style_str("#0f172a");
                ctx.begin_path();
                let _ = ctx.arc(side * 4.6, -8.5, 1.1, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_bodies(&self) {
            let ctx = &self.ctx;
            for b in &self.bodies {
                let font_px = (b.radius * 2.25).round();
                ctx.save();
                let _ = ctx.translate(b.x, b.y);
                let _ = ctx.rotate(b.angle);

                ctx.set_font(&format!("800 {font_px}px 'Inter', system-ui, sans-serif"));
                ctx.set_text_align("center");
                ctx.set_text_baseline("middle");

                // 2.5D rear bevel extrusion shadow
                ctx.set_fill_style_str("rgba(12, 74, 110, 0.85)");
                let _ = ctx.fill_text(&b.label, 5.0, 7.0);

                // Glossy multi-stop gradient face
                let g = ctx.create_linear_gradient(0.0, -b.radius, 0.0, b.radius);
                let _ = g.add_color_stop(0.0, "#ffffff");
                let _ = g.add_color_stop(0.45, "#bae6fd");
                let _ = g.add_color_stop(1.0, "#38bdf8");

                ctx.set_shadow_color("rgba(56, 189, 248, 0.42)");
                ctx.set_shadow_blur(18.0);
                ctx.set_fill_style_canvas_gradient(&g);
                let _ = ctx.fill_text(&b.label, 0.0, 0.0);

                ctx.set_shadow_blur(0.0);
                ctx.set_line_width(2.0);
                ctx.set_stroke_style_str("rgba(255, 255, 255, 0.72)");
                let _ = ctx.stroke_text(&b.label, 0.0, 0.0);

                ctx.restore();
            }
        }

        fn draw_front_wave(&self) {
            let ctx = &self.ctx;
            let h = self.height;

            ctx.save();
            ctx.begin_path();
            ctx.move_to(0.0, h);
            self.trace_wave_surface(0.0);
            ctx.line_to(self.width, h);
            ctx.close_path();

            let grad = ctx.create_linear_gradient(0.0, h * WATER_SURFACE_RATIO - 10.0, 0.0, h);
            if self.winter {
                let _ = grad.add_color_stop(0.0, "rgba(125, 211, 252, 0.34)");
                let _ = grad.add_color_stop(0.32, "rgba(14, 116, 144, 0.46)");
                let _ = grad.add_color_stop(1.0, "rgba(4, 24, 52, 0.78)");
            } else {
                let _ = grad.add_color_stop(0.0, "rgba(56, 189, 248, 0.32)");
                let _ = grad.add_color_stop(0.36, "rgba(2, 132, 199, 0.44)");
                let _ = grad.add_color_stop(1.0, "rgba(5, 28, 60, 0.78)");
            }
            ctx.set_fill_style_canvas_gradient(&grad);
            ctx.fill();

            // Meniscus bright specular rim
            ctx.begin_path();
            self.trace_wave_surface(0.0);
            ctx.set_line_width(2.6);
            ctx.set_stroke_style_str(if self.winter {
                "rgba(224, 242, 254, 0.85)"
            } else {
                "rgba(186, 230, 253, 0.78)"
            });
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
            ctx.line_to(0.0, h - 16.0);
            ctx.quadratic_curve_to(w * 0.28, h - 28.0, w * 0.56, h - 16.0);
            ctx.quadratic_curve_to(w * 0.8, h - 7.0, w, h - 20.0);
            ctx.line_to(w, h);
            ctx.close_path();

            let floor_grad = ctx.create_linear_gradient(0.0, h - 28.0, 0.0, h);
            let _ = floor_grad.add_color_stop(0.0, "#102a45");
            let _ = floor_grad.add_color_stop(1.0, "#061120");
            ctx.set_fill_style_canvas_gradient(&floor_grad);
            ctx.fill();
            ctx.restore();
        }

        fn draw_bubbles(&self) {
            let ctx = &self.ctx;
            ctx.save();
            for b in &self.bubbles {
                ctx.set_stroke_style_str("rgba(186, 230, 253, 0.48)");
                ctx.set_line_width(1.2);
                ctx.begin_path();
                let _ = ctx.arc(b.x, b.y, b.r, 0.0, TAU);
                ctx.stroke();

                ctx.set_fill_style_str("rgba(255, 255, 255, 0.35)");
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
            self.trace_wave_surface(-7.0);
            for i in (0..n).rev() {
                let x = (i as f64) * step;
                let y = self.water_y[i] + 14.0;
                ctx.line_to(x, y);
            }
            ctx.close_path();

            let ice_g = ctx.create_linear_gradient(
                0.0,
                self.height * WATER_SURFACE_RATIO - 10.0,
                0.0,
                self.height * WATER_SURFACE_RATIO + 22.0,
            );
            let _ = ice_g.add_color_stop(0.0, "rgba(240, 249, 255, 0.86)");
            let _ = ice_g.add_color_stop(0.48, "rgba(186, 230, 253, 0.72)");
            let _ = ice_g.add_color_stop(1.0, "rgba(125, 211, 252, 0.56)");
            ctx.set_fill_style_canvas_gradient(&ice_g);
            ctx.fill();

            ctx.set_line_width(2.0);
            ctx.set_stroke_style_str("rgba(255, 255, 255, 0.85)");
            ctx.stroke();

            // Procedural stress fracture lines visible above threshold
            if !self.cracks.is_empty() {
                ctx.set_stroke_style_str("rgba(255, 255, 255, 0.94)");
                ctx.set_line_width(1.65);
                ctx.set_line_cap("round");
                for c in &self.cracks {
                    if self.ice_stress >= c.threshold {
                        ctx.begin_path();
                        ctx.move_to(c.x1, c.y1);
                        ctx.line_to(c.x2, c.y2);
                        ctx.stroke();
                    }
                }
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
                ctx.set_global_alpha(s.melt.clamp(0.0, 0.9));

                ctx.begin_path();
                for (pi, &(px, py)) in s.pts.iter().enumerate() {
                    if pi == 0 {
                        ctx.move_to(px, py);
                    } else {
                        ctx.line_to(px, py);
                    }
                }
                ctx.close_path();

                ctx.set_fill_style_str("rgba(224, 242, 254, 0.82)");
                ctx.fill();
                ctx.set_line_width(1.4);
                ctx.set_stroke_style_str("rgba(255, 255, 255, 0.92)");
                ctx.stroke();
                ctx.restore();
            }
        }

        fn draw_droplets(&self) {
            let ctx = &self.ctx;
            ctx.save();
            for d in &self.droplets {
                ctx.set_global_alpha((d.life * 1.1).clamp(0.0, 0.9));
                ctx.set_fill_style_str(if d.icy { "#e0f2fe" } else { "#bae6fd" });
                ctx.begin_path();
                let _ = ctx.arc(d.x, d.y, d.r, 0.0, TAU);
                ctx.fill();
            }
            ctx.restore();
        }

        fn draw_snow(&self) {
            let ctx = &self.ctx;
            ctx.save();
            ctx.set_fill_style_str("#f0f9ff");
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

            // Resize listener
            {
                let eng = Rc::clone(&engine);
                let cb = Closure::new(move |_e: Event| {
                    eng.borrow_mut().resize();
                });
                let _ =
                    window.add_event_listener_with_callback("resize", cb.as_ref().unchecked_ref());
                engine.borrow_mut().resize_cb = Some(cb);
            }

            // Mobile DeviceMotion (shake detection)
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
                    if mag > 6.5 {
                        guard.trigger_shake(
                            (jx * 28.0).clamp(-360.0, 360.0),
                            (jy * 24.0).clamp(-260.0, 260.0),
                        );
                    }
                });
                let _ = window
                    .add_event_listener_with_callback("devicemotion", cb.as_ref().unchecked_ref());
                engine.borrow_mut().motion_cb = Some(cb);
            }

            // Mobile DeviceOrientation (horizon tilt)
            {
                let eng = Rc::clone(&engine);
                let cb = Closure::new(move |e: Event| {
                    let Ok(orient) = e.dyn_into::<DeviceOrientationEvent>() else {
                        return;
                    };
                    if let Some(gamma) = orient.gamma() {
                        eng.borrow_mut().target_tilt_x = (gamma / 42.0).clamp(-0.55, 0.55);
                    }
                });
                let _ = window.add_event_listener_with_callback(
                    "deviceorientation",
                    cb.as_ref().unchecked_ref(),
                );
                engine.borrow_mut().orient_cb = Some(cb);
            }

            // 60fps requestAnimationFrame loop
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
                260.0
            } else {
                -260.0
            };
            guard.trigger_shake(dir, 220.0);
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

    /// Requests iOS 13+ DeviceMotion permission synchronously within user click gesture.
    pub fn request_motion_permission(mut tilt_label: dioxus::prelude::Signal<String>) {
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

    pub fn request_motion_permission(mut tilt_label: dioxus::prelude::Signal<String>) {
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
    #[props(default = "404 — Lost at Sea".to_string())] heading_tag: String,
    #[props(default = String::new())] path_hint: String,
    #[props(default = "Drifted out of chart — drag the floating numbers, shake your window, tilt your phone, or freeze the tide.".to_string())]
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

            header { class: "lost-sea-brand",
                h1 { class: "lost-sea-brand-title",
                    "FastMojoApp"
                    span { class: "lost-sea-brand-sep", " · {heading_tag}" }
                }
                p { class: "lost-sea-brand-sub",
                    if !path_hint.is_empty() {
                        code { "{path_hint}" }
                        " "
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
                heading_tag: "Server Down — Lost at Sea".to_string(),
                path_hint: bad_path,
                subtitle: "The FastMojoApp backend isn't responding right now — wait a moment or click Retry Connection.".to_string(),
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
                heading_tag: "404 — Lost at Sea".to_string(),
                path_hint: bad_path,
                subtitle: "drifted out of chart — drag the 4·0·4, shake your window, tilt your phone, or freeze the tide.".to_string(),
                cta_label: "Take me home".to_string(),
                on_cta: move |_| {
                    nav.push(Route::Home {});
                },
            }
        }
    }
}
