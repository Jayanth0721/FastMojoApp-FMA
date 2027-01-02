//! Pure helpers, FPS monitor JS bootstrap, and reusable EQ slider for `media_player`.

use dioxus::prelude::*;

pub(super) fn extract_local_stream_id(url: &str) -> Option<String> {
    let without_query = url.split('?').next().unwrap_or(url);
    let rest = without_query.split("/api/media/local-stream/").nth(1)?;
    let id = rest.split('/').next().unwrap_or("").trim();
    let is_desktop_hash =
        id.starts_with("f_") && id.len() == 18 && id[2..].bytes().all(|b| b.is_ascii_hexdigit());
    let is_android_id = (id.starts_with("v_") || id.starts_with("a_"))
        && id.len() > 2
        && id[2..].bytes().all(|b| b.is_ascii_digit());
    if is_desktop_hash || is_android_id {
        Some(id.to_string())
    } else {
        None
    }
}

pub(super) fn is_web_playable_audio_codec(codec: &str) -> bool {
    matches!(
        codec.trim().to_ascii_uppercase().as_str(),
        "AAC" | "MP3" | "OPUS" | "VORBIS" | "FLAC" | "PCM_S16LE" | "PCM_F32LE"
    )
}

// Genuine live FPS counter — measures decoded video frames using
// requestVideoFrameCallback (fallback: getVideoPlaybackQuality().totalVideoFrames).
// ``start()`` begins counting frames and ``dioxus.send``s the measured frames/sec
// roughly once per second; ``stop()`` cancels the loop and sends 0.
pub(super) const FPS_SETUP_JS: &str = r#"
window.__fma_fps = window.__fma_fps || {
    running: false,
    timerId: null,
    rvfcId: null,
    videoEl: null,
    lastFrames: 0,
    lastTime: 0,
    start: function() {
        if (this.running) return;
        this.running = true;
        this.lastFrames = 0;
        this.lastTime = performance.now();
        var self = this;
        function getVideo() {
            return document.querySelector('.player-video');
        }
        function emit(fps) {
            try { dioxus.send(Math.round(fps * 10) / 10); } catch (_) {}
        }
        function tickQuality() {
            if (!self.running) return;
            var v = getVideo();
            var now = performance.now();
            var elapsed = (now - self.lastTime) / 1000;
            if (v && !v.paused && v.getVideoPlaybackQuality && elapsed >= 0.8) {
                var q = v.getVideoPlaybackQuality();
                var cur = q.totalVideoFrames || 0;
                if (self.lastFrames > 0 && cur >= self.lastFrames) {
                    emit((cur - self.lastFrames) / elapsed);
                }
                self.lastFrames = cur;
                self.lastTime = now;
            } else if (v && v.paused) {
                emit(0);
                self.lastFrames = (v.getVideoPlaybackQuality && v.getVideoPlaybackQuality().totalVideoFrames) || 0;
                self.lastTime = now;
            }
            self.timerId = setTimeout(tickQuality, 1000);
        }
        var v0 = getVideo();
        if (v0 && typeof v0.requestVideoFrameCallback === 'function') {
            self.videoEl = v0;
            var vFrames = 0;
            var onFrame = function(now, meta) {
                if (!self.running) return;
                vFrames++;
                var dt = (now - self.lastTime) / 1000;
                if (dt >= 1.0) {
                    emit(vFrames / dt);
                    vFrames = 0;
                    self.lastTime = now;
                }
                var curV = getVideo() || self.videoEl;
                if (curV && typeof curV.requestVideoFrameCallback === 'function') {
                    self.videoEl = curV;
                    self.rvfcId = curV.requestVideoFrameCallback(onFrame);
                }
            };
            self.rvfcId = v0.requestVideoFrameCallback(onFrame);
        } else {
            self.timerId = setTimeout(tickQuality, 1000);
        }
    },
    stop: function() {
        this.running = false;
        if (this.timerId) { clearTimeout(this.timerId); this.timerId = null; }
        if (this.videoEl && this.rvfcId && typeof this.videoEl.cancelVideoFrameCallback === 'function') {
            try { this.videoEl.cancelVideoFrameCallback(this.rvfcId); } catch (_) {}
        }
        this.rvfcId = null;
        this.videoEl = null;
        try { dioxus.send(0); } catch (_) {}
    }
};
"#;

#[component]
pub(super) fn EqBandSlider(
    label: &'static str,
    min: f64,
    max: f64,
    band_idx: usize,
    mut val: Signal<f64>,
) -> Element {
    rsx! {
        div { class: "eq-band-row",
            span { class: "eq-band-label", "{label}" }
            input {
                class: "eq-slider",
                r#type: "range",
                min: "{min}",
                max: "{max}",
                step: "0.5",
                value: "{val()}",
                oninput: move |e| {
                    if let Ok(v) = e.value().parse::<f64>() {
                        val.set(v);
                        spawn(async move {
                            let _ = document::eval(&format!(
                                "if (window.__fastmojo_player) window.__fastmojo_player.setEqBand({band_idx}, {v});"
                            ));
                        });
                    }
                },
            }
            span { class: "eq-gain-val", "{val():+0.1} dB" }
        }
    }
}
