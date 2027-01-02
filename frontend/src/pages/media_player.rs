use dioxus::prelude::*;

use super::media::ActivePlayItem;
use super::media_helpers::{stop_active_streaming_session, sync_favorites_to_device};
use super::media_helpers::*;
use crate::api::types::{
    MediaAudioTrack, MediaSubtitleTrack, NormalStreamEnableResponse, PartyCreateResponse,
};
use crate::api::use_api_client;
use crate::app::Route;
use crate::components::gesture_prefs::load_gesture_prefs;
use crate::components::icons::{Icon, IconKind};
use crate::components::js_bridge::{
    player_mute_toggle, player_screenshot, player_seek, player_toggle, print_page,
    set_player_volume, sleep,
};
use crate::components::toast::use_toast;
use crate::pages::LostAtSeaView;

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

fn is_web_playable_audio_codec(codec: &str) -> bool {
    matches!(
        codec.trim().to_ascii_uppercase().as_str(),
        "AAC" | "MP3" | "OPUS" | "VORBIS" | "FLAC" | "PCM_S16LE" | "PCM_F32LE"
    )
}

// Genuine live FPS counter — measures the render loop with requestAnimationFrame
// (the same technique games and online video frame-rate checkers use).
// ``start()`` begins counting frames and ``dioxus.send``s the measured frames/sec
// roughly once per second; ``stop()`` cancels the loop and sends 0.
const FPS_SETUP_JS: &str = r#"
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
pub(super) fn MediaPlayerModal(
    item: ActivePlayItem,
    playlist: Vec<String>,
    on_select: EventHandler<String>,
    on_delete: EventHandler<String>,
    on_rename: EventHandler<(String, String)>,
    on_close: EventHandler<()>,
) -> Element {
    let api = use_api_client();
    let mut toast = use_toast();
    let nav = use_navigator();
    let filename = item.name.clone();
    let url = item.url.clone();
    let is_local = item.is_local;
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    let is_video =
        ["mp4", "avi", "mkv", "mov", "webm", "flv", "wmv", "m4v"].contains(&ext.as_str());
    let is_audio =
        ["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "aac", "wma", "opus"].contains(&ext.as_str());
    let is_image =
        ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff"].contains(&ext.as_str());

    // Customizable gesture shortcuts (Settings -> Gesture Shortcuts)
    let gesture_prefs = use_signal(load_gesture_prefs);

    // MX Player & VLC Advanced State
    let mut screen_locked = use_signal(|| false);
    let mut is_expanded = use_signal(|| false);
    let mut hw_mode = use_signal(|| "HW"); // HW, HW+, SW
    let mut volume = use_signal(|| 100.0_f64); // 0.0 to 200.0%
    let mut playback_rate = use_signal(|| 1.0_f64);
    let mut aspect_ratio = use_signal(|| "contain".to_string());
    let mut frame_rate_mode = use_signal(|| 0.0f64); // 0.0 = Auto | 24.0 | 30.0 | 60.0 Hz
    let mut show_fps = use_signal(|| false);
    // Read the persisted "Show Live FPS" preference from localStorage so the
    // player honors the Settings toggle on this device.
    use_effect(move || {
        spawn(async move {
            let mut ev = document::eval(
                "try { dioxus.send(localStorage.getItem('fma_show_fps') || '0'); } catch (_) { dioxus.send('0'); }"
            );
            if let Ok(val) = ev.recv::<String>().await {
                show_fps.set(val == "1");
            }
        });
    });

    let mut live_fps = use_signal(|| 0.0_f64); // Genuine measured render FPS, streamed ~1/sec

    // Start/Stop the requestAnimationFrame FPS measurement based on the
    // persisted "Show Live FPS" preference. Measures the genuine render loop
    // (same technique games and online frame-rate checkers use).
    use_effect(move || {
        let enabled = show_fps();
        spawn(async move {
            let _ = document::eval(FPS_SETUP_JS);
            if enabled {
                let _ = document::eval("window.__fma_fps.stop();"); // ensure clean state before start
                let mut stream = document::eval("window.__fma_fps.start();");
                loop {
                    match stream.recv::<f64>().await {
                        Ok(fps) => live_fps.set(fps),
                        Err(_) => break,
                    }
                }
            } else {
                let _ = document::eval("window.__fma_fps.stop();");
                live_fps.set(0.0);
            }
        });
    });

    let mut rotation = use_signal(|| 0_i32);
    let mut mirror_mode = use_signal(|| false);
    let mut night_mode = use_signal(|| false);
    let loop_mode = use_signal(|| false);
    let mut is_muted = use_signal(|| false);
    let size_badge_text = item
        .size
        .map(format_file_size)
        .unwrap_or_else(|| "Local File".to_string());
    let ext_badge_text = ext.to_uppercase();

    // Audio Sync & Equalizer
    let mut audio_delay = use_signal(|| 0.0_f64); // -2.0 to +2.0 seconds
    let mut eq_preset = use_signal(|| "flat");
    let eq_band_bass = use_signal(|| 0.0_f64);
    let eq_band_low_mid = use_signal(|| 0.0_f64);
    let eq_band_mid = use_signal(|| 0.0_f64);
    let eq_band_high_mid = use_signal(|| 0.0_f64);
    let eq_band_treble = use_signal(|| 0.0_f64);

    // Subtitles
    let mut sub_filename = use_signal(|| None::<String>);
    let mut sub_offset = use_signal(|| 0.0_f64); // -5.0 to +5.0 seconds
    let mut sub_size = use_signal(|| 22_i32); // 14 to 40 px
    let mut sub_color = use_signal(|| "#ffffff".to_string());
    let mut sub_bg_opacity = use_signal(|| 0_i32); // 0 to 100% (default transparent)
    let mut sub_outline = use_signal(|| "shadow".to_string()); // "shadow", "outline", "glow", "none"
    let mut sub_weight = use_signal(|| "bold".to_string()); // "normal", "bold"

    // Drawers / Panels: "subtitles", "audio_eq", "shortcuts", "info", "share", "queue", "details", "trim"
    let mut drawer = use_signal(|| None::<&'static str>);

    // Lossless Clip Trim State
    let mut trim_start = use_signal(|| 0.0_f64);
    let mut trim_end = use_signal(|| 10.0_f64);
    let mut trim_name = use_signal(String::new);
    let mut trim_busy = use_signal(|| false);
    let mut trim_result = use_signal(|| None::<String>);

    // Multi-Audio & Built-In Subtitle Track State
    let mut audio_tracks = use_signal(Vec::<MediaAudioTrack>::new);
    let mut embedded_subtitles = use_signal(Vec::<MediaSubtitleTrack>::new);
    let mut selected_audio_track = use_signal(|| None::<usize>);
    let mut selected_sub_track = use_signal(|| None::<usize>);
    let mut html5_audio_tracks_mode = use_signal(|| false);
    let mut alt_start_sec = use_signal(|| 0.0_f64);
    let mut alt_audio_failed = use_signal(|| false);
    let mut alt_stream_nonce = use_signal(|| 0_u64);
    let mut resume_time_after_switch = use_signal(|| None::<f64>);

    // MX-Style Simplified Player HUD & Custom Seekbar State
    let mut quick_strip_open = use_signal(|| false);
    let mut sub_settings_open = use_signal(|| false);
    let mut sub_custom_open = use_signal(|| false);
    let mut sub_visible = use_signal(|| true);
    let mut audio_only_mode = use_signal(|| false);
    let fav_key_init = extract_local_stream_id(&url).unwrap_or_else(|| filename.clone());
    let mut vid_fav = use_signal(|| false);
    {
        let fk = fav_key_init.clone();
        use_effect(move || {
            let fk_c = fk.clone();
            spawn(async move {
                let fk_j = serde_json::to_string(&fk_c).unwrap_or_else(|_| "\"\"".to_string());
                let mut ev = document::eval(&format!(
                    "try {{ const l = JSON.parse(localStorage.getItem('fma_gallery_favs') || '[]'); dioxus.send(Array.isArray(l) && l.includes({fk_j})); }} catch (_) {{ dioxus.send(false); }}"
                ));
                if let Ok(is_f) = ev.recv::<bool>().await {
                    vid_fav.set(is_f);
                }
            });
        });
    }
    let mut seek_theme = use_signal(|| "circle".to_string()); // "circle", "bar", "f1", "bus", "custom"
    let mut seek_custom_src = use_signal(|| "🚀".to_string());
    let mut seek_custom_is_img = use_signal(|| false);
    let mut aspect_frame_url = use_signal(String::new);

    use_effect(move || {
        if drawer() == Some("aspect") {
            spawn(async move {
                let mut ev = document::eval(
                    "try {
                        const v = document.querySelector('.player-video');
                        if (v && v.videoWidth > 0 && v.videoHeight > 0) {
                            const c = document.createElement('canvas');
                            c.width = 320;
                            c.height = Math.max(90, Math.round(320 * v.videoHeight / v.videoWidth));
                            const ctx = c.getContext('2d');
                            ctx.drawImage(v, 0, 0, c.width, c.height);
                            dioxus.send(c.toDataURL('image/jpeg', 0.75));
                        } else {
                            dioxus.send('');
                        }
                    } catch (_) {
                        dioxus.send('');
                    }",
                );
                if let Ok(frame) = ev.recv::<String>().await {
                    aspect_frame_url.set(frame);
                }
            });
        }
    });

    // Image Viewer & Inspector State
    let mut zoom = use_signal(|| 1.0_f64);
    let mut photo_edit_open = use_signal(|| false);
    let mut photo_filter = use_signal(|| "none"); // "none", "vivid", "mono", "warm"
    let mut photo_slideshow = use_signal(|| false);
    let mut photo_dims = use_signal(|| {
        if let (Some(w), Some(h)) = (item.width, item.height) {
            format!("{w} × {h}")
        } else {
            "— × —".to_string()
        }
    });
    let mut photo_date_str = use_signal(|| "—".to_string());
    let mut photo_time_str = use_signal(String::new);
    let mut renaming_info = use_signal(|| false);
    let mut rename_draft = use_signal(|| filename.clone());
    let mut confirm_delete = use_signal(|| false);
    let mut share_feedback = use_signal(|| None::<String>);
    let mut video_duration = use_signal(|| None::<f64>);

    // Streaming Error -> Lost at Sea Fallback + Wireless Cast + Movie Party + Projector Mode
    let mut media_error = use_signal(|| None::<String>);
    let mut normal_cast_info = use_signal(|| None::<NormalStreamEnableResponse>);
    let mut normal_cast_busy = use_signal(|| false);
    let mut active_party = use_signal(|| None::<PartyCreateResponse>);
    let mut party_auth_mode = use_signal(|| "qr".to_string());
    let mut party_join_rem = use_signal(|| 300_i64);
    let mut party_viewers = use_signal(|| 0_usize);
    let mut party_busy = use_signal(|| false);
    let mut projector_mode = use_signal(|| false);

    // Sync inspector fields whenever active item updates
    let mod_stamp_sec = item.modified;
    let init_dims = if let (Some(w), Some(h)) = (item.width, item.height) {
        Some(format!("{w} × {h}"))
    } else {
        None
    };
    let item_name_sync = filename.clone();
    let item_url_sync = url.clone();
    let api_tracks = api.clone();
    use_effect(use_reactive(
        (&item_name_sync, &mod_stamp_sec, &item_url_sync),
        move |(cur_name, mod_sec, cur_url)| {
            rename_draft.set(cur_name.clone());
            renaming_info.set(false);
            confirm_delete.set(false);
            share_feedback.set(None);
            media_error.set(None);
            normal_cast_info.set(None);
            active_party.set(None);
            projector_mode.set(false);
            audio_tracks.set(Vec::new());
            embedded_subtitles.set(Vec::new());
            selected_audio_track.set(None);
            selected_sub_track.set(None);
            html5_audio_tracks_mode.set(false);
            alt_start_sec.set(0.0);
            alt_audio_failed.set(false);
            let local_stream_id = if is_local {
                extract_local_stream_id(&cur_url)
            } else {
                None
            };
            if is_video && (!is_local || local_stream_id.is_some()) {
                let api = api_tracks.clone();
                let track_file = cur_name.clone();
                spawn(async move {
                    let tracks_res = if let Some(lid) = local_stream_id {
                        api.get_local_media_tracks_and_subs(&lid).await
                    } else {
                        api.get_media_tracks_and_subs(&track_file).await
                    };
                    if let Ok(bundle) = tracks_res {
                        if !bundle.tracks.is_empty() {
                            html5_audio_tracks_mode.set(false);
                            selected_audio_track.set(Some(bundle.tracks[0].audio_index));
                        }
                        audio_tracks.set(bundle.tracks);
                        embedded_subtitles.set(bundle.subtitles);
                    }
                });
            }
            if let Some(d) = init_dims.clone() {
                photo_dims.set(d);
            }
            if let Some(sec) = mod_sec {
                let mut date_sig = photo_date_str;
                let mut time_sig = photo_time_str;
                spawn(async move {
                    let mut ev = document::eval(&format!(
                    "let d = new Date({sec} * 1000);
                     if (!isNaN(d.getTime())) {{
                         let dateStr = d.toLocaleDateString(undefined, {{ day: 'numeric', month: 'long', year: 'numeric' }});
                         let timeStr = d.toLocaleTimeString(undefined, {{ hour: '2-digit', minute: '2-digit', hour12: false }});
                         dioxus.send(dateStr + '\\n' + timeStr);
                     }}"
                ));
                    if let Ok(res) = ev.recv::<String>().await {
                        let mut sp = res.splitn(2, '\n');
                        date_sig.set(sp.next().unwrap_or("—").to_string());
                        time_sig.set(sp.next().unwrap_or("").to_string());
                    }
                });
            } else {
                photo_date_str.set("Session file".to_string());
                photo_time_str.set(String::new());
            }
        },
    ));

    use_effect(move || match drawer() {
        Some("info") => {
            spawn(async move {
                let _ = document::eval(
                    "if (window.__fastmojo_motion) window.__fastmojo_motion.springInfoSheetUp();",
                );
            });
        }
        Some("share") => {
            spawn(async move {
                let _ = document::eval(
                    "if (window.__fastmojo_motion) window.__fastmojo_motion.springShareModal();",
                );
            });
        }
        _ => {}
    });

    // Read video duration from the HTML5 element when the info sheet opens (photos leave None).
    use_effect(move || {
        if drawer() == Some("info") && is_video {
            spawn(async move {
                let mut ev = document::eval(
                    "let v = document.querySelector('.player-video'); \
                     if (v && !isNaN(v.duration)) dioxus.send(String(v.duration)); \
                     else dioxus.send('');"
                );
                if let Ok(res) = ev.recv::<String>().await {
                    if let Ok(s) = res.parse::<f64>() {
                        if s.is_finite() && s > 0.0 {
                            video_duration.set(Some(s));
                        }
                    }
                }
            });
        }
    });

    // Synchronize `<audio id="theatre-alt-audio">` and `<video>` mute/volume state AFTER Dioxus commits DOM updates
    let url_for_audio_sync = url.clone();
    use_effect(move || {
        if !is_video {
            return;
        }
        let tracks_snap = audio_tracks.read();
        let cur_idx = selected_audio_track();
        let selected_meta =
            cur_idx.and_then(|idx| tracks_snap.iter().find(|t| t.audio_index == idx));
        let has_source = !is_local || extract_local_stream_id(&url_for_audio_sync).is_some();
        let needs_alt = !html5_audio_tracks_mode()
            && !alt_audio_failed()
            && has_source
            && match (cur_idx, selected_meta) {
                (Some(idx), Some(meta)) => idx > 0 || !is_web_playable_audio_codec(&meta.codec),
                (Some(idx), None) => idx > 0,
                (None, _) => false,
            };
        let muted_flag = is_muted();
        let vol_pct = volume();
        let start_s = alt_start_sec();
        let _nonce = alt_stream_nonce();
        spawn(async move {
            let _ = document::eval(&format!(
                "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) \
                 window.__fastmojo_player.syncAltAudio({needs_alt}, {muted_flag}, {vol_pct}, {start_s:.3});"
            ));
        });
    });

    let mut queue = use_signal(|| playlist.clone());
    use_effect(use_reactive(&playlist, move |pl| {
        queue.set(pl);
    }));
    let mut repeat_mode = use_signal(|| "off".to_string());
    let mut is_shuffle = use_signal(|| false);
    let mut dragged_index = use_signal(|| None::<usize>);

    let current_idx = queue.read().iter().position(|n| n == &filename);
    let prev_name = current_idx
        .and_then(|idx| idx.checked_sub(1))
        .and_then(|idx| queue.read().get(idx).cloned());
    let next_name = current_idx.and_then(|idx| queue.read().get(idx + 1).cloned());

    // Initialize Web Audio Engine (Gain 200%, DelayNode, BiquadFilter 5-Band EQ) on mount
    use_effect(move || {
        spawn(async move {
            let _ = document::eval(
                r#"
                window.__fastmojo_player = window.__fastmojo_player || {
                    audioCtx: null,
                    sourceNode: null,
                    gainNode: null,
                    delayNode: null,
                    filters: [],
                    init: function() {
                        let v = document.querySelector('.player-video');
                        if (!v) return;
                        try {
                            if (!this.audioCtx) {
                                let AudioCtx = window.AudioContext || window.webkitAudioContext;
                                if (AudioCtx) this.audioCtx = new AudioCtx();
                            }
                            if (this.audioCtx && !this.sourceNode) {
                                this.sourceNode = this.audioCtx.createMediaElementSource(v);
                                this.gainNode = this.audioCtx.createGain();
                                this.delayNode = this.audioCtx.createDelay(5.0);
                                let freqs = [60, 250, 1000, 4000, 12000];
                                let types = ['lowshelf', 'peaking', 'peaking', 'peaking', 'highshelf'];
                                this.filters = freqs.map((freq, i) => {
                                    let f = this.audioCtx.createBiquadFilter();
                                    f.type = types[i];
                                    f.frequency.value = freq;
                                    f.gain.value = 0;
                                    return f;
                                });
                                let last = this.sourceNode.connect(this.delayNode);
                                for (let f of this.filters) { last = last.connect(f); }
                                last.connect(this.gainNode).connect(this.audioCtx.destination);
                            }
                            if (this.audioCtx && this.audioCtx.state === 'suspended') {
                                this.audioCtx.resume();
                            }
                        } catch(e) {
                            console.warn("FastMojo Web Audio init:", e);
                        }
                    },
                    setVolume: function(percent) {
                        let clamped = Math.max(0, Math.min(200, Math.round(percent)));
                        window.__fma_volume = clamped;
                        let gainVal = clamped / 100.0;
                        let alt = document.getElementById('theatre-alt-audio');
                        if (window.__fma_has_alt && alt && alt.getAttribute('src')) {
                            alt.volume = Math.min(1.0, gainVal);
                            if (this.gainNode) this.gainNode.gain.value = 0;
                        } else if (this.gainNode) {
                            this.gainNode.gain.value = gainVal;
                        } else {
                            let v = document.querySelector('.player-video');
                            if (v) v.volume = Math.min(1.0, gainVal);
                        }
                    },
                    syncAltAudio: function(hasAlt, uiMuted, volPct, startSec) {
                        let v = document.querySelector('.player-video');
                        let alt = document.getElementById('theatre-alt-audio');
                        window.__fma_has_alt = !!hasAlt;
                        if (typeof startSec === 'number' && isFinite(startSec)) {
                            window.__fma_alt_start_sec = Math.max(0, startSec);
                        }
                        if (!v) return;
                        this.init();
                        if (this.audioCtx && this.audioCtx.state === 'suspended') {
                            this.audioCtx.resume().catch(function(){});
                        }
                        if (hasAlt && alt && alt.getAttribute('src')) {
                            v.muted = true;
                            if (this.gainNode) this.gainNode.gain.value = 0;
                            alt.muted = !!uiMuted;
                            alt.playbackRate = v.playbackRate || 1.0;
                            alt.volume = Math.min(1.0, Math.max(0, Math.min(200, volPct || 100)) / 100.0);
                            let base = window.__fma_alt_start_sec || 0;
                            let relTarget = Math.max(0, (v.currentTime || 0) - base);
                            if (alt.readyState >= 1 && isFinite(relTarget) && Math.abs((alt.currentTime || 0) - relTarget) > 0.45) {
                                try {
                                    if (alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                        alt.currentTime = relTarget;
                                    }
                                } catch (_) {}
                            }
                            if (!v.paused) alt.play().catch(function(){});
                            else alt.pause();
                        } else {
                            if (alt) {
                                try { alt.pause(); alt.removeAttribute('src'); } catch (_) {}
                            }
                            v.muted = !!uiMuted;
                            this.setVolume(volPct || 100);
                        }
                    },
                    gestureHudTimer: null,
                    showGestureHud: function(label) {
                        let el = document.getElementById('theatre-gesture-hud');
                        if (!el) return;
                        el.textContent = label;
                        el.classList.add('is-visible');
                        clearTimeout(this.gestureHudTimer);
                        this.gestureHudTimer = setTimeout(function() {
                            el.classList.remove('is-visible');
                        }, 750);
                    },
                    setBrightness: function(norm) {
                        let b = Math.max(0.05, Math.min(1.0, norm));
                        window.__fma_brightness = b;
                        if (window.FastMojoNative) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_brightness', value: b }));
                            } catch (_) {}
                        } else {
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.style.setProperty('--fma-brightness', String((0.35 + b * 0.95).toFixed(3)));
                        }
                    },
                    resetBrightness: function() {
                        window.__fma_brightness = 0.75;
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) r.style.removeProperty('--fma-brightness');
                        if (window.FastMojoNative) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify({ type: 'set_brightness', value: -1 }));
                            } catch (_) {}
                        }
                    },
                    bindGestures: function() {
                        let self = this;
                        let stage = document.querySelector('.theatre-video-stage');
                        if (!stage || stage.dataset.gesturesBound === '1') return;
                        stage.dataset.gesturesBound = '1';
                        stage.style.touchAction = 'none';
                        let vInit = document.querySelector('.player-video');
                        if (vInit) vInit.style.touchAction = 'none';
                        if (typeof window.__fma_volume !== 'number') window.__fma_volume = 100;
                        if (typeof window.__fma_brightness !== 'number') window.__fma_brightness = 0.75;
                        let activeId = null;
                        let startX = 0, startY = 0, startVol = 100, startBright = 0.75, startTime = 0, startDur = 0;
                        let lastX = 0, lastY = 0;
                        let pendingSeekTime = null;
                        let stageRect = null;
                        let dragMode = null;
                        let fmtSeek = function(sec) {
                            sec = Math.max(0, Math.floor(sec || 0));
                            let m = Math.floor(sec / 60), s = sec % 60;
                            return m + ':' + (s < 10 ? '0' : '') + s;
                        };
                        let readGesturePrefs = function() {
                            let defaults = {
                                gallery_swipe: 'next_prev',
                                gallery_double_tap: 'favorite',
                                video_swipe_h: 'next_prev',
                                video_swipe_v: 'volume_brightness',
                                video_double_tap: 'fullscreen'
                            };
                            let pick = function(v, allowed, fb) {
                                return allowed.indexOf(v) >= 0 ? v : fb;
                            };
                            try {
                                let raw = localStorage.getItem('fma_gesture_prefs');
                                if (!raw) return defaults;
                                let p = JSON.parse(raw) || {};
                                return {
                                    gallery_swipe: pick(p.gallery_swipe, ['next_prev', 'off'], defaults.gallery_swipe),
                                    gallery_double_tap: pick(p.gallery_double_tap, ['favorite', 'controls', 'off'], defaults.gallery_double_tap),
                                    video_swipe_h: pick(p.video_swipe_h, ['next_prev', 'seek', 'off'], defaults.video_swipe_h),
                                    video_swipe_v: pick(p.video_swipe_v, ['volume_brightness', 'volume', 'brightness', 'off'], defaults.video_swipe_v),
                                    video_double_tap: pick(p.video_double_tap, ['fullscreen', 'play_pause', 'seek', 'off'], defaults.video_double_tap)
                                };
                            } catch (_) {
                                return defaults;
                            }
                        };
                        let shouldIgnore = function(target) {
                            if (!target || !target.closest) return false;
                            return !!target.closest('button, input, a, select, label, .mx-top-bar, .mx-quick-strip, .mx-bottom-bar, .player-drawer-backdrop, .projector-silent-overlay, .theatre-scrubber-bar');
                        };
                        let beginGesture = function(id, x, y, target) {
                            let root = document.getElementById('fastmojo-theatre-root');
                            if (root && root.classList.contains('is-locked')) return false;
                            if (shouldIgnore(target)) return false;
                            let v = document.querySelector('.player-video');
                            activeId = id;
                            startX = x;
                            startY = y;
                            lastX = x;
                            lastY = y;
                            stageRect = stage.getBoundingClientRect();
                            startVol = typeof window.__fma_volume === 'number' ? window.__fma_volume : 100;
                            startBright = typeof window.__fma_brightness === 'number' ? window.__fma_brightness : 0.75;
                            startTime = v ? (v.currentTime || 0) : 0;
                            startDur = v && isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                            pendingSeekTime = null;
                            dragMode = null;
                            return true;
                        };
                        let moveGesture = function(id, x, y, ev) {
                            if (activeId === null || id !== activeId || !stageRect) return;
                            lastX = x;
                            lastY = y;
                            let dx = x - startX;
                            let dy = y - startY;
                            let prefs = readGesturePrefs();
                            if (!dragMode) {
                                if (Math.abs(dx) > 10 && Math.abs(dx) >= Math.abs(dy)) {
                                    if (prefs.video_swipe_h === 'off') return;
                                    dragMode = 'seek';
                                } else if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) {
                                    if (prefs.video_swipe_v === 'off') return;
                                    let relX = (startX - stageRect.left) / Math.max(1, stageRect.width);
                                    if (prefs.video_swipe_v === 'volume') {
                                        dragMode = 'volume';
                                    } else if (prefs.video_swipe_v === 'brightness') {
                                        dragMode = 'brightness';
                                    } else {
                                        dragMode = relX >= 0.5 ? 'volume' : 'brightness';
                                    }
                                }
                            }
                            if (!dragMode) return;
                            if (ev && ev.cancelable) ev.preventDefault();
                            if (dragMode === 'seek') {
                                if (prefs.video_swipe_h === 'seek') {
                                    let span = Math.min(120, Math.max(30, startDur || 120));
                                    let delta = Math.round((dx / Math.max(1, stageRect.width)) * span);
                                    let target = Math.max(0, startTime + delta);
                                    if (startDur > 0) target = Math.min(startDur, target);
                                    self.showGestureHud((delta >= 0 ? '+' : '') + delta + 's (' + fmtSeek(target) + ')');
                                } else if (dx < -45) {
                                    let nxt = document.getElementById('theatre-next-btn');
                                    self.showGestureHud(nxt ? 'Next video »' : 'Last video');
                                } else if (dx > 45) {
                                    let prv = document.getElementById('theatre-prev-btn');
                                    self.showGestureHud(prv ? '« Previous video' : 'First video');
                                }
                            } else if (dragMode === 'volume') {
                                let deltaRatio = -dy / Math.max(120, stageRect.height);
                                let nextVol = Math.max(0, Math.min(200, Math.round(startVol + deltaRatio * 200)));
                                self.setVolume(nextVol);
                                self.showGestureHud('Volume ' + nextVol + '%');
                            } else {
                                let deltaRatio = -dy / Math.max(120, stageRect.height);
                                let nextBright = Math.max(0.05, Math.min(1.0, startBright + deltaRatio));
                                self.setBrightness(nextBright);
                                self.showGestureHud('Brightness ' + Math.round(nextBright * 100) + '%');
                            }
                        };
                        let finishGesture = function(id, tapX) {
                            if (activeId === null || id !== activeId) return;
                            let wasDrag = dragMode !== null;
                            let wasMode = dragMode;
                            let seekCommit = pendingSeekTime;
                            let rect = stageRect;
                            let x = typeof tapX === 'number' ? tapX : lastX;
                            activeId = null;
                            dragMode = null;
                            pendingSeekTime = null;
                            stageRect = null;
                            if (wasDrag) {
                                if (wasMode === 'seek') {
                                    let dxFinal = x - startX;
                                    let prefs = readGesturePrefs();
                                    if (prefs.video_swipe_h === 'seek') {
                                        let v = document.querySelector('.player-video');
                                        if (v) {
                                            let baseDur = startDur || (isFinite(v.duration) && v.duration > 0 ? v.duration : 0);
                                            let span = Math.min(120, Math.max(30, baseDur || 120));
                                            let delta = Math.round((dxFinal / Math.max(1, rect ? rect.width : 300)) * span);
                                            let target = Math.max(0, startTime + delta);
                                            if (baseDur > 0) target = Math.min(baseDur, target);
                                            v.currentTime = target;
                                            self.syncScrubberUi(target, v.duration || 0);
                                            self.showGestureHud((delta >= 0 ? '+' : '') + delta + 's');
                                        }
                                    } else if (prefs.video_swipe_h === 'next_prev') {
                                        if (dxFinal < -45) {
                                            let nxt = document.getElementById('theatre-next-btn');
                                            if (nxt) nxt.click();
                                        } else if (dxFinal > 45) {
                                            let prv = document.getElementById('theatre-prev-btn');
                                            if (prv) prv.click();
                                        }
                                    }
                                }
                                return;
                            }
                            if (!rect) return;
                            let root = document.getElementById('fastmojo-theatre-root');
                            if (root && root.classList.contains('is-locked')) return;
                            let v = document.querySelector('.player-video');
                            if (!v) return;
                            let relX = (x - rect.left) / Math.max(1, rect.width);
                            if (relX < 0.33) {
                                let t = Math.max(0, (v.currentTime || 0) - 10);
                                v.currentTime = t;
                                self.syncScrubberUi(t, v.duration || 0);
                                self.showGestureHud('« 10s');
                            } else if (relX > 0.67) {
                                let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : (v.currentTime || 0) + 10;
                                let t = Math.min(dur, (v.currentTime || 0) + 10);
                                v.currentTime = t;
                                self.syncScrubberUi(t, v.duration || 0);
                                self.showGestureHud('10s »');
                            } else {
                                if (v.paused) {
                                    v.play().catch(function(){});
                                    self.showGestureHud('Playing');
                                } else {
                                    v.pause();
                                    self.showGestureHud('Paused');
                                }
                            }
                        };
                        let cancelGesture = function(id) {
                            if (activeId !== null && id === activeId) {
                                activeId = null;
                                dragMode = null;
                                pendingSeekTime = null;
                                stageRect = null;
                            }
                        };
                        // Dedicated touch events (passive: false) prevent Android WebView from hijacking horizontal swipe.
                        stage.addEventListener('touchstart', function(ev) {
                            if (!ev.touches || ev.touches.length !== 1) return;
                            let t = ev.touches[0];
                            if (beginGesture('t' + t.identifier, t.clientX, t.clientY, ev.target) && ev.cancelable) {
                                ev.preventDefault();
                            }
                        }, { passive: false });
                        stage.addEventListener('touchmove', function(ev) {
                            if (!ev.touches || ev.touches.length !== 1) return;
                            let t = ev.touches[0];
                            moveGesture('t' + t.identifier, t.clientX, t.clientY, ev);
                        }, { passive: false });
                        stage.addEventListener('touchend', function(ev) {
                            let t = ev.changedTouches && ev.changedTouches[0];
                            if (!t) return;
                            if (dragMode !== null && ev.cancelable) ev.preventDefault();
                            finishGesture('t' + t.identifier, t.clientX);
                        }, { passive: false });
                        stage.addEventListener('touchcancel', function(ev) {
                            let t = ev.changedTouches && ev.changedTouches[0];
                            if (t) cancelGesture('t' + t.identifier);
                        }, { passive: true });
                        // Pointer events for mouse / pen (skip touch so Android never double-fires).
                        stage.addEventListener('pointerdown', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            if (ev.button !== 0 && ev.pointerType === 'mouse') return;
                            if (!beginGesture(ev.pointerId, ev.clientX, ev.clientY, ev.target)) return;
                            if (stage.setPointerCapture && ev.pointerId !== undefined) {
                                try { stage.setPointerCapture(ev.pointerId); } catch (_) {}
                            }
                        });
                        stage.addEventListener('pointermove', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            moveGesture(ev.pointerId, ev.clientX, ev.clientY, ev);
                        });
                        stage.addEventListener('pointerup', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            if (stage.releasePointerCapture && ev.pointerId !== undefined) {
                                try { stage.releasePointerCapture(ev.pointerId); } catch (_) {}
                            }
                            finishGesture(ev.pointerId, ev.clientX);
                        });
                        stage.addEventListener('pointercancel', function(ev) {
                            if (ev.pointerType === 'touch') return;
                            cancelGesture(ev.pointerId);
                        });
                    },
                    setAudioDelay: function(sec) {
                        if (this.delayNode) {
                            this.delayNode.delayTime.value = Math.max(0, Math.min(5.0, sec));
                        }
                    },
                    setEqPreset: function(preset) {
                        let presets = {
                            'flat': [0, 0, 0, 0, 0],
                            'bass_boost': [8, 5, 1, 0, 0],
                            'vocal': [-2, 2, 7, 5, 1],
                            'cinema': [6, 3, -1, 4, 6],
                            'rock': [5, 3, -1, 3, 5],
                            'treble_boost': [-1, 0, 2, 6, 8]
                        };
                        let gains = presets[preset] || presets['flat'];
                        if (this.filters) {
                            gains.forEach((g, i) => {
                                if (this.filters[i]) this.filters[i].gain.value = g;
                            });
                        }
                    },
                    setEqBand: function(bandIdx, db) {
                        if (this.filters && this.filters[bandIdx]) {
                            this.filters[bandIdx].gain.value = db;
                        }
                    },
                    takeScreenshot: function(title) {
                        let v = document.querySelector('.player-video');
                        if (!v || !v.videoWidth || !v.videoHeight) return;
                        let canvas = document.createElement('canvas');
                        canvas.width = v.videoWidth;
                        canvas.height = v.videoHeight;
                        let ctx = canvas.getContext('2d', { alpha: false, willReadFrequently: false });
                        if (ctx) {
                            ctx.imageSmoothingEnabled = true;
                            ctx.imageSmoothingQuality = 'high';
                            ctx.drawImage(v, 0, 0, canvas.width, canvas.height);
                            canvas.toBlob(function(blob) {
                                if (!blob) return;
                                let url = URL.createObjectURL(blob);
                                let a = document.createElement('a');
                                let safeTitle = (title || 'movie').replace(/[^a-zA-Z0-9._-]/g, '_');
                                let curTime = Math.floor(v.currentTime);
                                let mins = Math.floor(curTime / 60);
                                let secs = curTime % 60;
                                a.download = safeTitle + '_master_' + canvas.width + 'x' + canvas.height + '_' + mins + 'm' + secs + 's.png';
                                a.href = url;
                                a.click();
                                setTimeout(function() { URL.revokeObjectURL(url); }, 15000);
                            }, 'image/png');
                        }
                    },
                    origCues: null,
                    setSubOffset: function(offsetSec) {
                        let v = document.querySelector('.player-video');
                        if (!v || !v.textTracks || !v.textTracks[0]) return;
                        let track = v.textTracks[0];
                        if (!track.cues) return;
                        if (!this.origCues || this.origCues.length !== track.cues.length) {
                            this.origCues = [];
                            for (let i = 0; i < track.cues.length; i++) {
                                this.origCues.push({ start: track.cues[i].startTime, end: track.cues[i].endTime });
                            }
                        }
                        for (let i = 0; i < track.cues.length; i++) {
                            if (this.origCues[i]) {
                                track.cues[i].startTime = Math.max(0, this.origCues[i].start + offsetSec);
                                track.cues[i].endTime = Math.max(0, this.origCues[i].end + offsetSec);
                            }
                        }
                    },
                    updateSubStyle: function(size, color, bgOpacity, outline, weight) {
                        let style = document.getElementById('sub-custom-style') || document.createElement('style');
                        style.id = 'sub-custom-style';
                        let alpha = (bgOpacity / 100.0).toFixed(2);
                        let shadowCss = 'none';
                        if (outline === 'shadow') {
                            shadowCss = '0 2px 4px rgba(0,0,0,0.9), 0 0 2px rgba(0,0,0,0.9)';
                        } else if (outline === 'outline') {
                            shadowCss = '-1.5px -1.5px 0 #000, 1.5px -1.5px 0 #000, -1.5px 1.5px 0 #000, 1.5px 1.5px 0 #000, 0 2px 4px rgba(0,0,0,0.8)';
                        } else if (outline === 'glow') {
                            shadowCss = '0 0 8px rgba(0,0,0,0.95), 0 0 12px rgba(0,0,0,0.8)';
                        }
                        let fontWeight = weight === 'bold' ? '700' : '500';
                        style.innerHTML = 'video::cue { font-size: ' + size + 'px !important; color: ' + color + ' !important; background-color: rgba(0, 0, 0, ' + alpha + ') !important; text-shadow: ' + shadowCss + ' !important; font-weight: ' + fontWeight + ' !important; font-family: "Roboto Medium", Roboto, "Segoe UI", sans-serif !important; line-height: 1.35 !important; } video.player-video::-webkit-media-text-track-container { transform: translateY(-56px) !important; transition: transform 200ms ease !important; } .player-theatre-root:not(.hud-hidden) video.player-video::-webkit-media-text-track-container { transform: translateY(-96px) !important; }';
                        if (!document.getElementById('sub-custom-style')) {
                            document.head.appendChild(style);
                        }
                    },
                    updateMetaBadge: function() {
                        let v = document.querySelector('.player-video');
                        let b = document.getElementById('theatre-live-meta');
                        if (v && b && v.videoWidth && v.videoHeight) {
                            let w = v.videoWidth;
                            let h = v.videoHeight;
                            let q = h >= 2160 ? '4K UHD' : (h >= 1440 ? '2K QHD' : (h >= 1080 ? '1080p FHD' : (h >= 720 ? '720p HD' : h + 'p')));
                            let dur = Math.floor(v.duration || 0);
                            let hours = Math.floor(dur / 3600);
                            let mins = Math.floor((dur % 3600) / 60);
                            let secs = dur % 60;
                            let durStr = (hours > 0 ? hours + 'h ' : '') + mins + 'm ' + secs + 's';
                            b.innerText = q + ' (' + w + '×' + h + ') • ' + durStr;
                            b.style.display = 'inline-flex';
                        }
                    },
                    fmtTime: function(sec) {
                        sec = Math.max(0, Math.floor(sec || 0));
                        let h = Math.floor(sec / 3600);
                        let m = Math.floor((sec % 3600) / 60);
                        let s = sec % 60;
                        let p = function(n) { return (n < 10 ? '0' : '') + n; };
                        return h > 0 ? (h + ':' + p(m) + ':' + p(s)) : (p(m) + ':' + p(s));
                    },
                    syncScrubberUi: function(cur, dur) {
                        let fill = document.getElementById('theatre-progress-fill');
                        let thumb = document.getElementById('theatre-scrubber-thumb');
                        let curTxt = document.getElementById('theatre-cur-time');
                        let remTxt = document.getElementById('theatre-rem-time');
                        let validDur = (isFinite(dur) && dur > 0) ? dur : 0;
                        let pct = validDur > 0 ? Math.max(0, Math.min(100, (cur / validDur) * 100)) : 0;
                        if (fill) fill.style.width = pct + '%';
                        if (thumb) thumb.style.left = pct + '%';
                        if (curTxt) curTxt.innerText = this.fmtTime(cur);
                        if (remTxt) remTxt.innerText = validDur > 0 ? ('-' + this.fmtTime(Math.max(0, validDur - cur))) : '--:--';
                    },
                    seekAtClientX: function(clientX) {
                        let v = document.querySelector('.player-video');
                        let t = document.getElementById('theatre-track-wrapper');
                        if (!v || !t) return;
                        let rect = t.getBoundingClientRect();
                        if (!rect.width) return;
                        let pct = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
                        let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
                        if (dur > 0) {
                            let target = pct * dur;
                            v.currentTime = target;
                            this.syncScrubberUi(target, dur);
                        }
                    },
                    bindScrubber: function() {
                        let self = this;
                        let t = document.getElementById('theatre-track-wrapper');
                        if (!t || t.dataset.seekBound === '1') return;
                        t.dataset.seekBound = '1';
                        let dragging = false;
                        t.addEventListener('pointerdown', function(ev) {
                            if (ev.button !== 0 && ev.pointerType === 'mouse') return;
                            ev.stopPropagation();
                            dragging = true;
                            if (t.setPointerCapture && ev.pointerId !== undefined) {
                                try { t.setPointerCapture(ev.pointerId); } catch (_) {}
                            }
                            self.seekAtClientX(ev.clientX);
                        });
                        t.addEventListener('pointermove', function(ev) {
                            if (!dragging) return;
                            ev.stopPropagation();
                            self.seekAtClientX(ev.clientX);
                        });
                        let endDrag = function(ev) {
                            if (!dragging) return;
                            dragging = false;
                            if (t.releasePointerCapture && ev.pointerId !== undefined) {
                                try { t.releasePointerCapture(ev.pointerId); } catch (_) {}
                            }
                        };
                        t.addEventListener('pointerup', endDrag);
                        t.addEventListener('pointercancel', endDrag);
                    },
                    bindVideo: function() {
                        let self = this;
                        let v = document.querySelector('.player-video');
                        if (!v) return;
                        this.init();
                        let updateMeta = function() {
                            if (v.videoWidth && v.videoHeight) {
                                let resBadge = document.getElementById('theatre-live-resolution');
                                if (resBadge) {
                                    resBadge.innerText = v.videoWidth + ' × ' + v.videoHeight;
                                    resBadge.style.display = 'inline-flex';
                                }
                            }
                            self.updateMetaBadge();
                            self.syncScrubberUi(v.currentTime || 0, v.duration || 0);
                        };
                        v.onloadedmetadata = updateMeta;
                        v.ondurationchange = updateMeta;
                        if (v.readyState >= 1) updateMeta();
                        v.ontimeupdate = function() {
                            self.syncScrubberUi(v.currentTime || 0, v.duration || 0);
                            if (v.videoWidth && v.videoHeight) updateMeta();
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src') && !alt.paused) {
                                let base = window.__fma_alt_start_sec || 0;
                                let relTarget = Math.max(0, (v.currentTime || 0) - base);
                                if (Math.abs((alt.currentTime || 0) - relTarget) > 0.45 && alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                    try { alt.currentTime = relTarget; } catch (_) {}
                                }
                            }
                        };
                        v.onplay = function() {
                            let btn = document.getElementById('theatre-play-btn');
                            if (btn) btn.classList.add('is-playing');
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.classList.remove('hud-hidden');
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src')) {
                                alt.playbackRate = v.playbackRate || 1.0;
                                alt.play().catch(function(){});
                            }
                        };
                        v.onpause = function() {
                            let btn = document.getElementById('theatre-play-btn');
                            if (btn) btn.classList.remove('is-playing');
                            let r = document.getElementById('fastmojo-theatre-root');
                            if (r) r.classList.remove('hud-hidden');
                            let alt = document.getElementById('theatre-alt-audio');
                            if (alt) alt.pause();
                        };
                        v.onseeked = function() {
                            let alt = document.getElementById('theatre-alt-audio');
                            if (window.__fma_has_alt && alt && alt.getAttribute('src') && isFinite(v.currentTime)) {
                                let base = window.__fma_alt_start_sec || 0;
                                let relTarget = Math.max(0, (v.currentTime || 0) - base);
                                if (v.currentTime >= base && alt.seekable && alt.seekable.length > 0 && relTarget <= alt.seekable.end(alt.seekable.length - 1)) {
                                    try { alt.currentTime = relTarget; } catch (_) {}
                                }
                            }
                        };
                        v.onratechange = function() {
                            let alt = document.getElementById('theatre-alt-audio');
                            if (alt) alt.playbackRate = v.playbackRate || 1.0;
                        };
                        if (v.readyState >= 1) updateMeta();
                        this.bindScrubber();
                        this.bindGestures();
                    }
                };
                window.__fastmojo_player.bindVideo();

                // Auto-hide HUD on inactivity
                let root = document.getElementById('fastmojo-theatre-root');
                if (root) {
                    let hideTimer = null;
                    let resetTimer = function() {
                        root.classList.remove('hud-hidden');
                        clearTimeout(hideTimer);
                        let v = document.querySelector('.player-video');
                        if (v && !v.paused && !root.classList.contains('is-locked')) {
                            hideTimer = setTimeout(function() {
                                root.classList.add('hud-hidden');
                            }, 2500);
                        }
                    };
                    root.onmousemove = resetTimer;
                    root.onclick = resetTimer;
                    resetTimer();

                    let updateFs = function() {
                        let isFs = !!(document.fullscreenElement || document.webkitFullscreenElement || document.mozFullScreenElement);
                        let r = document.getElementById('fastmojo-theatre-root');
                        if (r) {
                            if (isFs) {
                                r.classList.add('is-fullscreen');
                                r.classList.add('is-expanded');
                            } else {
                                r.classList.remove('is-fullscreen');
                                r.classList.remove('is-expanded');
                            }
                        }
                        let bar = document.getElementById('theatre-status-meta-bar');
                        if (bar) {
                            bar.style.display = isFs ? 'none' : 'flex';
                        }
                    };
                    document.addEventListener('fullscreenchange', updateFs);
                    document.addEventListener('webkitfullscreenchange', updateFs);
                    document.addEventListener('mozfullscreenchange', updateFs);
                    window.addEventListener('resize', updateFs);
                    updateFs();
                }
            "#,
            );
        });
    });

    // Helper filters string based on Night Mode and HW+ mode
    let filter_style = if night_mode() {
        "sepia(28%) brightness(85%) contrast(92%) brightness(var(--fma-brightness, 1))"
    } else if hw_mode() == "HW+" {
        "contrast(108%) saturate(106%) brightness(102%) brightness(var(--fma-brightness, 1))"
    } else {
        "brightness(var(--fma-brightness, 1))"
    };

    let transform_style = format!(
        "rotate({}deg) scaleX({})",
        rotation(),
        if mirror_mode() { -1 } else { 1 }
    );

    let (video_object_fit, video_aspect_style) = match aspect_ratio().as_str() {
        "cover" => ("cover", "width: 100%; height: 100%;"),
        "1.43" => (
            "fill",
            "aspect-ratio: 1.43 / 1; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "1.90" => (
            "cover",
            "aspect-ratio: 1.9 / 1; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "16:9" => (
            "fill",
            "aspect-ratio: 16 / 9; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "4:3" => (
            "fill",
            "aspect-ratio: 4 / 3; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "21:9" => (
            "fill",
            "aspect-ratio: 21 / 9; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        "2.39" => (
            "fill",
            "aspect-ratio: 2.39 / 1; max-width: 100%; max-height: 100%; width: auto; height: auto;",
        ),
        _ => ("contain", "width: 100%; height: 100%;"),
    };

    let preview_shadow = match sub_outline().as_str() {
        "outline" => "-1.5px -1.5px 0 #000, 1.5px -1.5px 0 #000, -1.5px 1.5px 0 #000, 1.5px 1.5px 0 #000, 0 2px 4px rgba(0,0,0,0.8)",
        "glow" => "0 0 8px rgba(0,0,0,0.95), 0 0 12px rgba(0,0,0,0.8)",
        "none" => "none",
        _ => "0 2px 4px rgba(0,0,0,0.9), 0 0 2px rgba(0,0,0,0.9)",
    };

    let bg_alpha = (sub_bg_opacity() as f64) / 100.0;
    let weight_val = if sub_weight() == "bold" { "700" } else { "500" };
    let preview_style = format!(
        "font-family: 'Roboto Medium', Roboto, 'Segoe UI', sans-serif; font-size: {}px; color: {}; background-color: rgba(0, 0, 0, {:.2}); text-shadow: {}; font-weight: {};",
        sub_size(), sub_color(), bg_alpha, preview_shadow, weight_val
    );

    let apply_sub_style = move |size: i32,
                                color: String,
                                opacity: i32,
                                outline: String,
                                weight: String| {
        spawn(async move {
            let _ = document::eval(&format!(
                "if (window.__fastmojo_player && window.__fastmojo_player.updateSubStyle) window.__fastmojo_player.updateSubStyle({size}, '{color}', {opacity}, '{outline}', '{weight}');"
            ));
        });
    };

    let key_prev = prev_name.clone();
    let key_next = next_name.clone();
    let slideshow_next = next_name.clone();

    // Sync Host Play / Pause / Seek / Rate -> Movie Party backend via JS event listeners
    use_effect(move || {
        let Some(party) = active_party.read().clone() else {
            let _ = document::eval("if (window.__fastmojo_host_sync_cleanup) { window.__fastmojo_host_sync_cleanup(); }");
            return;
        };
        let pid = party.party_id.clone();
        let hsec = party.host_secret.clone();
        spawn(async move {
            let _ = document::eval(&format!(
                r#"(function() {{
                    if (window.__fastmojo_host_sync_cleanup) window.__fastmojo_host_sync_cleanup();
                    const v = document.querySelector('.player-video');
                    if (!v) return;
                    const url = '/api/party/' + encodeURIComponent({pid:?}) + '/control';
                    const hsec = {hsec:?};
                    let lastSentAt = 0;
                    function pushSync(action, force) {{
                        const now = Date.now();
                        if (!force && now - lastSentAt < 650) return;
                        lastSentAt = now;
                        fetch(url, {{
                            method: 'POST',
                            headers: {{ 'Content-Type': 'application/json' }},
                            body: JSON.stringify({{
                                host_secret: hsec,
                                action: action,
                                position_sec: isFinite(v.currentTime) ? v.currentTime : 0,
                                playback_rate: v.playbackRate || 1.0,
                                duration_sec: isFinite(v.duration) ? v.duration : 0
                            }})
                        }}).catch(function(){{}});
                    }}
                    const onPlay = function() {{ pushSync('play', true); }};
                    const onPause = function() {{ pushSync('pause', true); }};
                    const onSeeked = function() {{ pushSync(v.paused ? 'pause' : 'play', true); }};
                    const onRate = function() {{ pushSync(v.paused ? 'pause' : 'play', true); }};
                    v.addEventListener('play', onPlay);
                    v.addEventListener('pause', onPause);
                    v.addEventListener('seeked', onSeeked);
                    v.addEventListener('ratechange', onRate);
                    const iv = setInterval(function() {{ pushSync(v.paused ? 'pause' : 'play', false); }}, 4000);
                    pushSync(v.paused ? 'pause' : 'play', true);
                    window.__fastmojo_host_sync_cleanup = function() {{
                        clearInterval(iv);
                        v.removeEventListener('play', onPlay);
                        v.removeEventListener('pause', onPause);
                        v.removeEventListener('seeked', onSeeked);
                        v.removeEventListener('ratechange', onRate);
                    }};
                }})();"#
            ));
        });
    });

    // Periodic countdown + viewer counter for active Movie Party
    {
        let api_poll = api.clone();
        use_effect(move || {
            let Some(party) = active_party.read().clone() else {
                return;
            };
            let api = api_poll.clone();
            let pid = party.party_id.clone();
            let hsec = party.host_secret.clone();
            spawn(async move {
                loop {
                    sleep(1000).await;
                    if active_party.peek().is_none() {
                        break;
                    }
                    let cur = party_join_rem();
                    if cur > 0 {
                        party_join_rem.set(cur - 1);
                    }
                    if cur % 4 == 0 {
                        if let Ok(st) = api.get_party_state(&pid, Some(&hsec)).await {
                            party_viewers.set(st.viewer_count);
                            party_join_rem.set(st.expires_in_sec);
                            if st.stopped {
                                active_party.set(None);
                                break;
                            }
                        }
                    }
                }
            });
        });
    }

    if let Some(err_txt) = media_error.read().clone() {
        let retry_fn = filename.clone();
        return rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                path_hint: retry_fn,
                subtitle: err_txt,
                cta_label: "Retry Stream".to_string(),
                on_cta: move |_| {
                    media_error.set(None);
                },
                secondary_label: Some("Back to Media".to_string()),
                on_secondary: move |_| {
                    media_error.set(None);
                    on_close.call(());
                },
            }
        };
    }

    let api_esc = api.clone();
    let fn_esc = filename.clone();
    let api_back = api.clone();
    let fn_back = filename.clone();

    rsx! {
        div {
            class: "media-player-overlay",
            tabindex: 0,
            onkeydown: move |e| {
                if renaming_info() {
                    if e.key() == Key::Escape {
                        renaming_info.set(false);
                    }
                    return;
                }
                if screen_locked() {
                    // When locked, only unlock shortcut (K or Esc) works
                    if e.key() == Key::Character("k".to_string()) || e.key() == Key::Character("K".to_string()) {
                        screen_locked.set(false);
                    }
                    return;
                }
                match e.key() {
                    Key::Escape => {
                        if confirm_delete() {
                            confirm_delete.set(false);
                        } else if drawer.read().is_some() {
                            drawer.set(None);
                        } else if is_expanded() {
                            is_expanded.set(false);
                            spawn(async move {
                                let _ = document::eval(
                                    "if (document.fullscreenElement) document.exitFullscreen().catch(function(){});
                                     let bar = document.getElementById('theatre-status-meta-bar');
                                     if (bar) bar.style.display = 'flex';
                                     let el = document.getElementById('fastmojo-theatre-root');
                                     if (el) { el.classList.remove('is-fullscreen'); el.classList.remove('is-expanded'); }"
                                );
                            });
                        } else {
                            let api_e = api_esc.clone();
                            let fn_e = fn_esc.clone();
                            spawn(async move {
                                let mut eval = document::eval(
                                    "if (document.fullscreenElement) { document.exitFullscreen(); return true; } return false;"
                                );
                                if let Ok(was_fs) = eval.recv::<bool>().await {
                                    if !was_fs {
                                        stop_active_streaming_session(&api_e, &fn_e, active_party, normal_cast_info, projector_mode);
                                        on_close.call(());
                                    }
                                } else {
                                    stop_active_streaming_session(&api_e, &fn_e, active_party, normal_cast_info, projector_mode);
                                    on_close.call(());
                                }
                            });
                        }
                    }
                    Key::Character(ref c) if c == " " => {
                        spawn(async move {
                            player_toggle();
                        });
                    }
                    Key::ArrowLeft => {
                        if is_image {
                            if let Some(ref p) = key_prev {
                                on_select.call(p.clone());
                            }
                        } else {
                            spawn(async move {
                                player_seek(-5.0);
                            });
                        }
                    }
                    Key::ArrowRight => {
                        if is_image {
                            if let Some(ref n) = key_next {
                                on_select.call(n.clone());
                            }
                        } else {
                            spawn(async move {
                                player_seek(5.0);
                            });
                        }
                    }
                    Key::Character(ref c) if c == "j" || c == "J" => {
                        spawn(async move {
                            player_seek(-10.0);
                        });
                    }
                    Key::Character(ref c) if c == "l" || c == "L" => {
                        spawn(async move {
                            player_seek(10.0);
                        });
                    }
                    Key::ArrowUp => {
                        let new_v = (volume() + 10.0).min(200.0);
                        volume.set(new_v);
                        spawn(async move {
                            set_player_volume(new_v as u32);
                        });
                    }
                    Key::ArrowDown => {
                        let new_v = (volume() - 10.0).max(0.0);
                        volume.set(new_v);
                        spawn(async move {
                            set_player_volume(new_v as u32);
                        });
                    }
                    Key::Character(ref c) if c == "m" || c == "M" => {
                        spawn(async move {
                            player_mute_toggle();
                        });
                    }
                    Key::Character(ref c) if c == "f" || c == "F" => {
                        let next = !is_expanded();
                        is_expanded.set(next);
                        spawn(async move {
                            let _ = document::eval(
                                "let el = document.getElementById('fastmojo-theatre-root');
                                 let bar = document.getElementById('theatre-status-meta-bar');
                                 if (el) {
                                     if (document.fullscreenElement) {
                                         document.exitFullscreen().catch(function(){});
                                         if (bar) bar.style.display = 'flex';
                                         el.classList.remove('is-fullscreen');
                                         el.classList.remove('is-expanded');
                                     } else {
                                         el.requestFullscreen().catch(function(){});
                                         if (bar) bar.style.display = 'none';
                                         el.classList.add('is-fullscreen');
                                         el.classList.add('is-expanded');
                                     }
                                 }"
                            );
                        });
                    }
                    Key::Character(ref c) if c == "s" || c == "S" => {
                        let fn_copy = filename.clone();
                        spawn(async move {
                            player_screenshot(&fn_copy);
                        });
                    }
                    Key::Character(ref c) if c == "k" || c == "K" => {
                        screen_locked.set(true);
                    }
                    Key::Character(ref c) if c == "n" || c == "N" => {
                        night_mode.set(!night_mode());
                    }
                    Key::Character(ref c) if c == "r" || c == "R" => {
                        rotation.set((rotation() + 90) % 360);
                    }
                    Key::Character(ref c) if c == "i" || c == "I" => {
                        if is_image {
                            if drawer() == Some("info") { drawer.set(None); } else { drawer.set(Some("info")); }
                        } else {
                            if drawer() == Some("details") { drawer.set(None); } else { drawer.set(Some("details")); }
                        }
                    }
                    _ => {}
                }
            },
            onclick: move |_| {
                if !screen_locked() && drawer.read().is_none() {
                    // background click
                }
            },

            div {
                id: "fastmojo-theatre-root",
                class: if screen_locked() { "player-theatre-root is-locked" } else { "player-theatre-root" },
                onclick: move |e| e.stop_propagation(),

                if is_video {
                    div {
                        class: "theatre-video-stage",
                        ondoubleclick: move |e| {
                            if !screen_locked() {
                                let action = gesture_prefs().video_double_tap.clone();
                                let cx = e.client_coordinates().x;
                                match action.as_str() {
                                    "off" => {}
                                    "play_pause" => {
                                        spawn(async move {
                                            let _ = document::eval(
                                                "let v = document.querySelector('.player-video');
                                                 if (!v) return;
                                                 if (v.paused) { v.play().catch(function(){}); } else { v.pause(); }
                                                 if (window.__fastmojo_player && window.__fastmojo_player.showGestureHud) {
                                                     window.__fastmojo_player.showGestureHud(v.paused ? 'Paused' : 'Playing');
                                                 }"
                                            );
                                        });
                                    }
                                    "seek" => {
                                        spawn(async move {
                                            let _ = document::eval(&format!(
                                                "let st = document.querySelector('.theatre-video-stage');
                                                 let rel = 0.5;
                                                 if (st) {{
                                                     let r = st.getBoundingClientRect();
                                                     rel = ({cx} - r.left) / Math.max(1, r.width);
                                                 }}
                                                 let v = document.querySelector('.player-video');
                                                 if (!v) return;
                                                 if (rel < 0.33) {{
                                                     v.currentTime = Math.max(0, (v.currentTime || 0) - 10);
                                                     if (window.__fastmojo_player) {{
                                                         if (window.__fastmojo_player.syncScrubberUi) window.__fastmojo_player.syncScrubberUi(v.currentTime, v.duration || 0);
                                                         if (window.__fastmojo_player.showGestureHud) window.__fastmojo_player.showGestureHud('« 10s');
                                                     }}
                                                 }} else if (rel > 0.67) {{
                                                     let dur = isFinite(v.duration) && v.duration > 0 ? v.duration : (v.currentTime || 0) + 10;
                                                     v.currentTime = Math.min(dur, (v.currentTime || 0) + 10);
                                                     if (window.__fastmojo_player) {{
                                                         if (window.__fastmojo_player.syncScrubberUi) window.__fastmojo_player.syncScrubberUi(v.currentTime, v.duration || 0);
                                                         if (window.__fastmojo_player.showGestureHud) window.__fastmojo_player.showGestureHud('10s »');
                                                     }}
                                                 }} else {{
                                                     if (v.paused) {{ v.play().catch(function(){{}}); }} else {{ v.pause(); }}
                                                     if (window.__fastmojo_player && window.__fastmojo_player.showGestureHud) {{
                                                         window.__fastmojo_player.showGestureHud(v.paused ? 'Paused' : 'Playing');
                                                     }}
                                                 }}"
                                            ));
                                        });
                                    }
                                    _ => {
                                        spawn(async move {
                                            let _ = document::eval(&format!(
                                                "let st = document.querySelector('.theatre-video-stage');
                                                 if (st) {{
                                                     let r = st.getBoundingClientRect();
                                                     let rel = ({cx} - r.left) / Math.max(1, r.width);
                                                     if (rel < 0.33 || rel > 0.67) return;
                                                 }}
                                                 let el = document.getElementById('fastmojo-theatre-root');
                                                 let bar = document.getElementById('theatre-status-meta-bar');
                                                 if (el) {{
                                                     if (document.fullscreenElement) {{
                                                         document.exitFullscreen().catch(function(){{}});
                                                         if (bar) bar.style.display = 'flex';
                                                         el.classList.remove('is-fullscreen');
                                                         el.classList.remove('is-expanded');
                                                     }} else {{
                                                         el.requestFullscreen().catch(function(){{}});
                                                         if (bar) bar.style.display = 'none';
                                                         el.classList.add('is-fullscreen');
                                                         el.classList.add('is-expanded');
                                                     }}
                                                 }}"
                                            ));
                                        });
                                    }
                                }
                            }
                        },
                        div {
                            id: "theatre-gesture-hud",
                            class: "theatre-gesture-hud",
                            aria_live: "polite",
                        }

                        {
                            let tracks_snap = audio_tracks.read();
                            let cur_idx = selected_audio_track();
                            let selected_meta = cur_idx.and_then(|idx| tracks_snap.iter().find(|t| t.audio_index == idx));
                            let start_sec_val = alt_start_sec();
                            let stream_nonce_val = alt_stream_nonce();
                            let needs_alt_audio = if html5_audio_tracks_mode() || alt_audio_failed() {
                                false
                            } else {
                                match (cur_idx, selected_meta) {
                                    (Some(idx), Some(meta)) => idx > 0 || !is_web_playable_audio_codec(&meta.codec),
                                    (Some(idx), None) => idx > 0,
                                    (None, _) => false,
                                }
                            };
                            let alt_audio_url: Option<String> = if is_video && needs_alt_audio {
                                let t_idx = cur_idx.unwrap_or(0);
                                if !is_local {
                                    Some(api.media_audio_stream_url_at(&filename, t_idx, start_sec_val))
                                } else if let Some(lid) = extract_local_stream_id(&url) {
                                    Some(api.local_audio_stream_url_at(&lid, t_idx, start_sec_val))
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            let has_alt_flag = alt_audio_url.is_some();
                            let muted_flag = is_muted();
                            let vol_pct = volume();
                            rsx! {
                                video {
                                    key: "{url}",
                                    src: "{url}",
                                    autoplay: true,
                                    muted: has_alt_flag || muted_flag,
                                    loop: loop_mode() || repeat_mode() == "one",
                                    class: "player-video",
                                    style: "object-fit: {video_object_fit}; {video_aspect_style} filter: {filter_style}; transform: {transform_style}; transition: transform 200ms ease, aspect-ratio 200ms ease;",
                                    onerror: move |_| {
                                        media_error.set(Some(
                                            "Unable to play or stream this media file right now. Check connection or try the Native player button.".to_string()
                                        ));
                                    },
                                    onloadedmetadata: move |_| {
                                        let seek_back = resume_time_after_switch();
                                        if seek_back.is_some() {
                                            resume_time_after_switch.set(None);
                                        }
                                        let tracks_empty_now = audio_tracks.read().is_empty();
                                        spawn(async move {
                                            if let Some(t) = seek_back {
                                                let _ = document::eval(&format!(
                                                    "let v = document.querySelector('.player-video'); if (v && {t} > 0) v.currentTime = {t};"
                                                ));
                                            }
                                            if tracks_empty_now {
                                                let mut ev = document::eval(
                                                    "try { \
                                                        const v = document.querySelector('.player-video'); \
                                                        if (v && v.audioTracks && v.audioTracks.length > 0) { \
                                                            const arr = []; \
                                                            for (let i = 0; i < v.audioTracks.length; i++) { \
                                                                const t = v.audioTracks[i]; \
                                                                arr.push(i + '\\t' + (t.language || 'und') + '\\t' + (t.label || '') + '\\t' + (t.enabled ? '1' : '0')); \
                                                            } \
                                                            dioxus.send(arr.join('\\n')); \
                                                        } else { dioxus.send(''); } \
                                                    } catch (_) { dioxus.send(''); }"
                                                );
                                                if let Ok(raw) = ev.recv::<String>().await {
                                                    if !raw.trim().is_empty() && audio_tracks.read().is_empty() {
                                                        let mut parsed = Vec::new();
                                                        let mut active_idx = None;
                                                        for line in raw.lines() {
                                                            let cols: Vec<&str> = line.split('\t').collect();
                                                            if cols.len() >= 4 {
                                                                let idx = cols[0].parse::<usize>().unwrap_or(parsed.len());
                                                                let lang = cols[1].to_string();
                                                                let title = cols[2].to_string();
                                                                let enabled = cols[3] == "1";
                                                                if enabled && active_idx.is_none() {
                                                                    active_idx = Some(idx);
                                                                }
                                                                parsed.push(MediaAudioTrack {
                                                                    stream_index: idx,
                                                                    audio_index: idx,
                                                                    codec: "BROWSER".to_string(),
                                                                    language: lang,
                                                                    title,
                                                                    channels: 0,
                                                                    bit_rate: None,
                                                                });
                                                            }
                                                        }
                                                        if !parsed.is_empty() {
                                                            html5_audio_tracks_mode.set(true);
                                                            selected_audio_track.set(Some(active_idx.unwrap_or(0)));
                                                            audio_tracks.set(parsed);
                                                        }
                                                    }
                                                }
                                            }
                                            let _ = document::eval("if (window.__fastmojo_player && window.__fastmojo_player.bindVideo) window.__fastmojo_player.bindVideo();");
                                            let _ = document::eval(&format!(
                                                "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) window.__fastmojo_player.syncAltAudio({has_alt_flag}, {muted_flag}, {vol_pct}, {start_sec_val:.3});"
                                            ));
                                        });
                                    },
                                    oncanplay: move |_| {
                                        spawn(async move {
                                            let _ = document::eval("if (window.__fastmojo_player && window.__fastmojo_player.bindScrubber) window.__fastmojo_player.bindScrubber();");
                                            let _ = document::eval(&format!(
                                                "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) window.__fastmojo_player.syncAltAudio({has_alt_flag}, {muted_flag}, {vol_pct}, {start_sec_val:.3});"
                                            ));
                                        });
                                    },
                                    onseeked: move |_| {
                                        if has_alt_flag {
                                            let base_sec = start_sec_val;
                                            spawn(async move {
                                                let mut ev = document::eval(&format!(
                                                    "try {{ \
                                                        const v = document.querySelector('.player-video'); \
                                                        const a = document.getElementById('theatre-alt-audio'); \
                                                        if (!v || !isFinite(v.currentTime)) {{ dioxus.send(''); return; }} \
                                                        const vc = v.currentTime; \
                                                        const ac = (a && isFinite(a.currentTime)) ? a.currentTime : 0; \
                                                        if (vc < ({base_sec} - 0.5) || Math.abs(vc - ({base_sec} + ac)) > 2.5) {{ \
                                                            dioxus.send(String(vc)); \
                                                        }} else {{ \
                                                            dioxus.send(''); \
                                                        }} \
                                                    }} catch (_) {{ dioxus.send(''); }}"
                                                ));
                                                if let Ok(raw) = ev.recv::<String>().await {
                                                    if let Ok(new_t) = raw.trim().parse::<f64>() {
                                                        alt_start_sec.set(new_t.max(0.0));
                                                        alt_stream_nonce.set(alt_stream_nonce() + 1);
                                                    }
                                                }
                                            });
                                        }
                                    },
                                    onended: {
                                        let next_track = next_name.clone();
                                        let on_select = on_select.clone();
                                        let queue = queue.clone();
                                        let fn_current = filename.clone();
                                        move |_| {
                                            if repeat_mode() == "one" {
                                                // Loop handled
                                            } else if is_shuffle() {
                                                let q = queue.read().clone();
                                                if q.len() > 1 {
                                                    let others: Vec<_> = q.into_iter().filter(|n| n != &fn_current).collect();
                                                    if let Some(pick) = others.first() {
                                                        on_select.call(pick.clone());
                                                    }
                                                }
                                            } else if let Some(nxt) = next_track.as_ref() {
                                                on_select.call(nxt.clone());
                                            } else if repeat_mode() == "all" {
                                                if let Some(first) = queue.read().first() {
                                                    on_select.call(first.clone());
                                                }
                                            }
                                        }
                                    },
                                }
                                if let Some(ref aurl) = alt_audio_url {
                                    audio {
                                        id: "theatre-alt-audio",
                                        key: "{aurl}:{stream_nonce_val}",
                                        src: "{aurl}",
                                        autoplay: true,
                                        preload: "auto",
                                        muted: muted_flag,
                                        loop: loop_mode() || repeat_mode() == "one",
                                        style: "display: none;",
                                        oncanplay: move |_| {
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) window.__fastmojo_player.syncAltAudio(true, {muted_flag}, {vol_pct}, {start_sec_val:.3});"
                                                ));
                                            });
                                        },
                                        onerror: move |_| {
                                            let wanted_track = cur_idx.unwrap_or(0);
                                            spawn(async move {
                                                let mut ev = document::eval(&format!(
                                                    "try {{ \
                                                        const v = document.querySelector('.player-video'); \
                                                        const rawSrc = v ? (v.currentSrc || v.src || '') : ''; \
                                                        const pos = v ? (v.currentTime || 0) : 0; \
                                                        if (window.FastMojoNative && rawSrc) {{ \
                                                            if (v) v.pause(); \
                                                            window.FastMojoNative.postMessage(JSON.stringify({{ \
                                                                type: 'native_player_open', \
                                                                url: rawSrc, \
                                                                positionSec: pos, \
                                                                audioTrack: {wanted_track} \
                                                            }})); \
                                                            dioxus.send('ANDROID'); \
                                                        }} else {{ \
                                                            dioxus.send('WEB'); \
                                                        }} \
                                                    }} catch (_) {{ dioxus.send('WEB'); }}"
                                                ));
                                                if let Ok("ANDROID") = ev.recv::<String>().await.as_deref() {
                                                    toast.info("Switched to Native ExoPlayer for multi-audio track");
                                                } else {
                                                    alt_audio_failed.set(true);
                                                    toast.info("Switched-track stream unavailable; restored video audio");
                                                }
                                            });
                                        },
                                    }
                                }
                            }
                        }

                        if projector_mode() {
                            div {
                                class: "projector-silent-overlay",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "projector-silent-card",
                                    span { class: "stream-mode-chip", "Projector Mode • Silent Background" }
                                    h3 { "Host Streaming Silently" }
                                    p {
                                        "Local audio/video dimmed and Windows idle sleep is inhibited. TV & Movie Party viewers keep watching uninterrupted."
                                    }
                                    div { class: "projector-silent-actions",
                                        if active_party.read().is_some() {
                                            span { class: "theatre-pill-badge", "{party_viewers()} watching" }
                                        }
                                        button {
                                            class: "button danger sm",
                                            onclick: {
                                                let api = api.clone();
                                                let fn_stop = filename.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let fn_s = fn_stop.clone();
                                                    let party_opt = active_party.read().clone();
                                                    let norm_opt = normal_cast_info.read().clone();
                                                    projector_mode.set(false);
                                                    active_party.set(None);
                                                    normal_cast_info.set(None);
                                                    spawn(async move {
                                                        let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                        if let Some(p) = party_opt {
                                                            let _ = api.control_party(&p.party_id, &p.host_secret, "stop", None, None, None, None, Some(false), None).await;
                                                        }
                                                        if norm_opt.is_some() {
                                                            let _ = api.disable_normal_stream(&fn_s).await;
                                                        }
                                                        let _ = api.set_projector_mode(false).await;
                                                    });
                                                    toast.info("Streaming & Projector Mode stopped; Windows sleep restored.");
                                                }
                                            },
                                            "Stop Streaming"
                                        }
                                        button {
                                            class: "button secondary sm",
                                            onclick: {
                                                let api = api.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let party_opt = active_party.read().clone();
                                                    projector_mode.set(false);
                                                    spawn(async move {
                                                        let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                        if let Some(p) = party_opt {
                                                            let _ = api.control_party(&p.party_id, &p.host_secret, "projector", None, None, None, None, Some(false), None).await;
                                                        } else {
                                                            let _ = api.set_projector_mode(false).await;
                                                        }
                                                    });
                                                }
                                            },
                                            "Show Local Video"
                                        }
                                    }
                                }
                            }
                        }

                        // Audio-Only / Background Mode dim overlay (video stream keeps playing)
                        if audio_only_mode() {
                            button {
                                class: "mx-audio-only-overlay",
                                r#type: "button",
                                aria_label: "Restore video display",
                                onclick: move |e| {
                                    e.stop_propagation();
                                    audio_only_mode.set(false);
                                },
                                Icon { kind: IconKind::Headphones, size: 42 }
                                span { class: "mx-audio-only-title", "Audio Only" }
                                span { class: "mx-audio-only-hint", "Tap to restore video" }
                            }
                        }

                                                // Screen Lock Shield (100% transparent, 0 quality loss, unlock at bottom)
                        if screen_locked() {
                            div { class: "screen-lock-shield",
                                onclick: move |e| e.stop_propagation(),
                                button {
                                    class: "unlock-screen-button",
                                    title: "Click to Unlock Controls (or press K)",
                                    aria_label: "Unlock player controls",
                                    onclick: move |_| screen_locked.set(false),
                                    Icon { kind: IconKind::Unlock, size: 16 }
                                    span { "Tap to Unlock" }
                                }
                            }
                        }
                    }

                    // Top Floating HUD Bar (MX-style: Back, Title, Audio, Subtitle, Decoder, Overflow)
                    if !screen_locked() {
                        div { class: "hud-top-bar mx-hud-top",
                            onclick: move |e| e.stop_propagation(),
                            div { class: "mx-top-left",
                                button {
                                    id: "theatre-back-btn",
                                    class: "mx-icon-btn",
                                    r#type: "button",
                                    title: "Back / Exit (Esc)",
                                    aria_label: "Exit player",
                                    onclick: move |_| {
                                        if is_expanded() {
                                            is_expanded.set(false);
                                            spawn(async move {
                                                let _ = document::eval(
                                                    "if (document.fullscreenElement) document.exitFullscreen().catch(function(){});
                                                     let el = document.getElementById('fastmojo-theatre-root');
                                                     if (el) { el.classList.remove('is-fullscreen'); el.classList.remove('is-expanded'); }"
                                                );
                                            });
                                        } else {
                                            stop_active_streaming_session(&api_back, &fn_back, active_party, normal_cast_info, projector_mode);
                                            on_close.call(());
                                        }
                                    },
                                    Icon { kind: IconKind::ChevronLeft, size: 22 }
                                }
                                div { class: "hud-movie-title mx-movie-title", title: "{filename}", "{filename}" }
                            }

                            div { class: "mx-top-right",
                                button {
                                    class: if drawer() == Some("audio_eq") { "mx-icon-btn active" } else { "mx-icon-btn" },
                                    r#type: "button",
                                    title: "Audio Track, Volume Boost & Equalizer",
                                    aria_label: "Audio track and equalizer",
                                    onclick: move |_| {
                                        if drawer() == Some("audio_eq") { drawer.set(None); } else { drawer.set(Some("audio_eq")); }
                                    },
                                    Icon { kind: IconKind::Music, size: 19 }
                                }
                                button {
                                    class: if drawer() == Some("subtitles") || sub_filename.read().is_some() { "mx-icon-btn active" } else { "mx-icon-btn" },
                                    r#type: "button",
                                    title: "Subtitles & Sync",
                                    aria_label: "Subtitles",
                                    onclick: move |_| {
                                        if drawer() == Some("subtitles") { drawer.set(None); } else { drawer.set(Some("subtitles")); }
                                    },
                                    Icon { kind: IconKind::Subtitles, size: 19 }
                                }
                                button {
                                    class: if drawer() == Some("decoder") { "mx-decoder-chip active" } else { "mx-decoder-chip" },
                                    r#type: "button",
                                    title: "Select Decoder Mode (HW / HW+ / SW)",
                                    aria_label: "Select decoder mode, currently {hw_mode()}",
                                    onclick: move |_| {
                                        if drawer() == Some("decoder") { drawer.set(None); } else { drawer.set(Some("decoder")); }
                                    },
                                    "{hw_mode()}"
                                }
                                button {
                                    class: if frame_rate_mode() > 0.0 { "mx-decoder-chip active" } else { "mx-decoder-chip" },
                                    r#type: "button",
                                    title: "Display Refresh / Frame Rate Match (Auto / 24 Hz / 30 Hz / 60 Hz)",
                                    aria_label: "Display refresh rate selector",
                                    onclick: move |_| {
                                        let next = match frame_rate_mode() as u32 {
                                            0 => 24.0,
                                            24 => 30.0,
                                            30 => 60.0,
                                            _ => 0.0,
                                        };
                                        frame_rate_mode.set(next);
                                        let label = if next > 0.0 { format!("{} Hz", next as u32) } else { "Auto".to_string() };
                                        let _ = document::eval(&format!(
                                            "try {{ if (window.FastMojoNative) {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'native_player_control', action: 'frame_rate', value: {next} }})); }} }} catch (_) {{}}"
                                        ));
                                        toast.info(format!("Refresh rate: {label}"));
                                    },
                                    if frame_rate_mode() > 0.0 {
                                        "{frame_rate_mode() as u32}Hz"
                                    } else {
                                        "FPS"
                                    }
                                }
                                // Live measured render FPS (readout only — genuine requestAnimationFrame measurement).
                                // Shown only when "Show Live FPS in Video Player" is enabled in Settings.
                                if show_fps() {
                                    span {
                                        class: format!(
                                            "mx-decoder-chip mx-fps-chip {}",
                                            if live_fps() > 0.0 { "is-live" } else { "" }
                                        ),
                                        title: "Live decoded video FPS (requestVideoFrameCallback)",
                                        aria_label: "Live video frame rate counter",
                                        if live_fps() > 0.0 {
                                            "{live_fps():.1} FPS"
                                        } else {
                                            "-- FPS"
                                        }
                                    }
                                }
                                button {
                                    class: "mx-decoder-chip",
                                    r#type: "button",
                                    title: "Open in Native Player (ExoPlayer / libmpv)",
                                    aria_label: "Open in native hardware player",
                                    onclick: move |_| {
                                        spawn(async move {
                                            let mut ev = document::eval(
                                                "try { \
                                                    const v = document.querySelector('.player-video'); \
                                                    const rawSrc = v ? (v.currentSrc || v.src || '') : ''; \
                                                    const pos = v ? (v.currentTime || 0) : 0; \
                                                    if (!rawSrc) { dioxus.send('NO_SRC'); return; } \
                                                    const msg = JSON.stringify({ type: 'native_player_open', url: rawSrc, positionSec: pos }); \
                                                    if (window.FastMojoNative) { if (v) v.pause(); window.FastMojoNative.postMessage(msg); dioxus.send('OK'); return; } \
                                                    if (window.ipc && window.ipc.postMessage) { if (v) v.pause(); window.ipc.postMessage(msg); dioxus.send('OK'); return; } \
                                                    dioxus.send('WEB'); \
                                                } catch (_) { dioxus.send('ERR'); }",
                                            );
                                            match ev.recv::<String>().await.as_deref() {
                                                Ok("OK") => toast.success("Launched Native Player"),
                                                Ok("WEB") => toast.info("Native player requires the Android or Windows Desktop app"),
                                                _ => toast.error("Could not launch native player"),
                                            }
                                        });
                                    },
                                    "Native"
                                }
                                button {
                                    class: if drawer() == Some("overflow") { "mx-icon-btn active" } else { "mx-icon-btn" },
                                    r#type: "button",
                                    title: "More Options (Cast, Movie Party, Seekbar Style, Trim, Info)",
                                    aria_label: "More player options",
                                    onclick: move |_| {
                                        if drawer() == Some("overflow") { drawer.set(None); } else { drawer.set(Some("overflow")); }
                                    },
                                    Icon { kind: IconKind::MoreVertical, size: 20 }
                                }
                            }
                        }

                        // Collapsible Left Quick-Icon Strip (Image 5)
                        div { class: "mx-quick-strip",
                            onclick: move |e| e.stop_propagation(),
                            button {
                                class: if drawer() == Some("audio_eq") { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: "Equalizer & Volume Boost",
                                aria_label: "Equalizer and volume boost",
                                onclick: move |_| {
                                    if drawer() == Some("audio_eq") { drawer.set(None); } else { drawer.set(Some("audio_eq")); }
                                },
                                Icon { kind: IconKind::Sliders, size: 19 }
                            }
                            button {
                                class: if (playback_rate() - 1.0).abs() > 0.01 { "mx-quick-btn mx-speed-btn active" } else { "mx-quick-btn mx-speed-btn" },
                                r#type: "button",
                                title: "Cycle Playback Speed",
                                aria_label: "Playback speed {playback_rate()}x, tap to cycle",
                                onclick: move |_| {
                                    let next_r = match playback_rate() {
                                        r if (r - 1.0).abs() < 0.05 => 1.25,
                                        r if (r - 1.25).abs() < 0.05 => 1.5,
                                        r if (r - 1.5).abs() < 0.05 => 2.0,
                                        r if (r - 2.0).abs() < 0.05 => 0.5,
                                        r if (r - 0.5).abs() < 0.05 => 0.75,
                                        _ => 1.0,
                                    };
                                    playback_rate.set(next_r);
                                    spawn(async move {
                                        let _ = document::eval(&format!(
                                            "let v = document.querySelector('.player-video'); if (v) v.playbackRate = {next_r};"
                                        ));
                                    });
                                },
                                if (playback_rate() - playback_rate().round()).abs() < 0.01 {
                                    "{playback_rate():.0}X"
                                } else {
                                    "{playback_rate()}X"
                                }
                            }
                            button {
                                class: if vid_fav() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: if vid_fav() { "Remove from Favourites" } else { "Add to Favourites" },
                                aria_label: if vid_fav() { "Remove from Favourites" } else { "Add to Favourites" },
                                aria_pressed: vid_fav(),
                                onclick: {
                                    let fk = fav_key_init.clone();
                                    let api_fav = api.clone();
                                    move |_| {
                                        let next = !vid_fav();
                                        vid_fav.set(next);
                                        let fk_j = serde_json::to_string(&fk).unwrap_or_else(|_| "\"\"".to_string());
                                        let _ = document::eval(&format!(
                                            "try {{ \
                                                let l = JSON.parse(localStorage.getItem('fma_gallery_favs') || '[]'); \
                                                if (!Array.isArray(l)) l = []; \
                                                const i = l.indexOf({fk_j}); \
                                                if ({next}) {{ if (i < 0) l.push({fk_j}); }} \
                                                else {{ if (i >= 0) l.splice(i, 1); }} \
                                                localStorage.setItem('fma_gallery_favs', JSON.stringify(l)); \
                                            }} catch (_) {{}}"
                                        ));
                                        sync_favorites_to_device(&api_fav, &[fk.clone()], next);
                                    }
                                },
                                svg {
                                    width: "19",
                                    height: "19",
                                    view_box: "0 0 24 24",
                                    fill: if vid_fav() { "#ef4444" } else { "none" },
                                    stroke: if vid_fav() { "#ef4444" } else { "currentColor" },
                                    stroke_width: "1.9",
                                    stroke_linecap: "round",
                                    stroke_linejoin: "round",
                                    path { d: "M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z" }
                                }
                            }
                            button {
                                class: "mx-quick-btn",
                                r#type: "button",
                                title: "Capture Frame Snapshot (S)",
                                aria_label: "Capture frame snapshot",
                                onclick: {
                                    let fn_copy = filename.clone();
                                    move |_| {
                                        let fn_str = fn_copy.clone();
                                        spawn(async move {
                                            let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.takeScreenshot('{fn_str}');"));
                                        });
                                    }
                                },
                                Icon { kind: IconKind::Camera, size: 19 }
                            }
                            button {
                                class: if audio_only_mode() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: "Audio-Only Background Mode",
                                aria_label: "Toggle audio-only mode",
                                aria_pressed: audio_only_mode(),
                                onclick: move |_| audio_only_mode.set(!audio_only_mode()),
                                Icon { kind: IconKind::Headphones, size: 19 }
                            }
                            button {
                                class: if rotation() != 0 { "mx-quick-btn active" } else { "mx-quick-btn" },
                                r#type: "button",
                                title: "Rotate Video 90° (R)",
                                aria_label: "Rotate video 90 degrees",
                                onclick: move |_| rotation.set((rotation() + 90) % 360),
                                Icon { kind: IconKind::Rotate, size: 19 }
                            }
                            if quick_strip_open() {
                                button {
                                    class: "mx-quick-btn",
                                    r#type: "button",
                                    title: "Rewind 10 seconds (J / ←)",
                                    aria_label: "Rewind 10 seconds",
                                    onclick: move |_| {
                                        spawn(async move {
                                            player_seek(-10.0);
                                        });
                                    },
                                    Icon { kind: IconKind::Rewind10, size: 19 }
                                }
                                button {
                                    class: "mx-quick-btn",
                                    r#type: "button",
                                    title: "Forward 10 seconds (L / →)",
                                    aria_label: "Forward 10 seconds",
                                    onclick: move |_| {
                                        spawn(async move {
                                            player_seek(10.0);
                                        });
                                    },
                                    Icon { kind: IconKind::Forward10, size: 19 }
                                }
                                button {
                                    class: if night_mode() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                    r#type: "button",
                                    title: "Night Mode",
                                    aria_label: "Toggle night mode",
                                    aria_pressed: night_mode(),
                                    onclick: move |_| night_mode.set(!night_mode()),
                                    Icon { kind: IconKind::Moon, size: 18 }
                                }
                                button {
                                    class: if mirror_mode() { "mx-quick-btn active" } else { "mx-quick-btn" },
                                    r#type: "button",
                                    title: "Mirror Video Horizontally",
                                    aria_label: "Toggle mirror mode",
                                    aria_pressed: mirror_mode(),
                                    onclick: move |_| mirror_mode.set(!mirror_mode()),
                                    Icon { kind: IconKind::FlipHorizontal, size: 18 }
                                }
                                button {
                                    class: if drawer() == Some("seek_theme") { "mx-quick-btn active" } else { "mx-quick-btn" },
                                    r#type: "button",
                                    title: "Seekbar Style (Circle, Bar, F1, Bus, Custom Photo/Sticker)",
                                    aria_label: "Seekbar style",
                                    onclick: move |_| {
                                        if drawer() == Some("seek_theme") { drawer.set(None); } else { drawer.set(Some("seek_theme")); }
                                    },
                                    Icon { kind: IconKind::Settings, size: 18 }
                                }
                            }
                            button {
                                class: "mx-quick-btn",
                                r#type: "button",
                                title: if quick_strip_open() { "Collapse quick tools" } else { "More quick tools" },
                                aria_label: if quick_strip_open() { "Collapse quick tools" } else { "More quick tools" },
                                aria_expanded: quick_strip_open(),
                                onclick: move |_| quick_strip_open.set(!quick_strip_open()),
                                if quick_strip_open() {
                                    Icon { kind: IconKind::ChevronLeft, size: 18 }
                                } else {
                                    Icon { kind: IconKind::ChevronRight, size: 18 }
                                }
                            }
                        }

                                                // Bottom Floating HUD Hub (3-Tier Categorized Structure)
                        div { class: "hud-bottom-hub",
                            onclick: move |e| e.stop_propagation(),

                            // Tier 1: Scrubber Lane (Full Width, flanked by Current Time & Remaining Time)
                            div { class: "theatre-scrubber-lane",
                                span { id: "theatre-cur-time", class: "theatre-time-badge time-current", "00:00" }
                                {
                                    let st = seek_theme();
                                    let track_cls = match st.as_str() {
                                        "f1" => "theatre-track-wrapper theme-f1",
                                        "bus" => "theatre-track-wrapper theme-bus",
                                        "bar" => "theatre-track-wrapper theme-bar",
                                        _ => "theatre-track-wrapper",
                                    };
                                    let thumb_cls = match st.as_str() {
                                        "bar" => "theatre-scrubber-thumb thumb-bar",
                                        "f1" | "bus" | "custom" => "theatre-scrubber-thumb thumb-emoji",
                                        _ => "theatre-scrubber-thumb",
                                    };
                                    rsx! {
                                        div {
                                            id: "theatre-track-wrapper",
                                            class: "{track_cls}",
                                            role: "slider",
                                            tabindex: "0",
                                            aria_label: "Seek timeline",
                                            title: "Click or drag to seek",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                let client_x = e.client_coordinates().x;
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "if (window.__fastmojo_player && window.__fastmojo_player.seekAtClientX) window.__fastmojo_player.seekAtClientX({client_x});"
                                                    ));
                                                });
                                            },
                                            div { id: "theatre-progress-fill", class: "theatre-progress-fill" }
                                            div { id: "theatre-scrubber-thumb", class: "{thumb_cls}",
                                                if st == "f1" {
                                                    span { class: "seek-emoji-badge", "🏎️" }
                                                } else if st == "bus" {
                                                    span { class: "seek-emoji-badge", "🚌" }
                                                } else if st == "custom" {
                                                    if seek_custom_is_img() {
                                                        img { src: "{seek_custom_src()}", class: "seek-custom-img", alt: "Seek" }
                                                    } else {
                                                        span { class: "seek-emoji-badge", "{seek_custom_src()}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                span { id: "theatre-rem-time", class: "theatre-time-badge time-remaining", "-00:00" }
                            }

                            // Single Bottom Transport Row (Image 5: Lock | Prev / Play / Next | Aspect + Fullscreen)
                            div { class: "mx-transport-row",
                                div { class: "mx-transport-left",
                                    button {
                                        class: "mx-icon-btn",
                                        r#type: "button",
                                        title: "Screen Lock (Kid Lock) - K",
                                        aria_label: "Lock player controls",
                                        onclick: move |_| screen_locked.set(true),
                                        Icon { kind: IconKind::Lock, size: 20 }
                                    }
                                    button {
                                        class: "mx-icon-btn mx-desktop-mute-btn",
                                        r#type: "button",
                                        title: "Mute / Unmute (M)",
                                        aria_label: if is_muted() { "Unmute audio" } else { "Mute audio" },
                                        aria_pressed: is_muted(),
                                        onclick: move |_| {
                                            let next_m = !is_muted();
                                            is_muted.set(next_m);
                                            let vol_pct = volume();
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "let a = document.getElementById('theatre-alt-audio'); \
                                                     if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) {{ \
                                                         window.__fastmojo_player.syncAltAudio(!!(a && a.getAttribute('src')), {next_m}, {vol_pct}); \
                                                     }} else {{ \
                                                         let v = document.querySelector('.player-video'); if (v) v.muted = {next_m}; \
                                                     }}"
                                                ));
                                            });
                                        },
                                        if is_muted() {
                                            Icon { kind: IconKind::VolumeMute, size: 20 }
                                        } else {
                                            Icon { kind: IconKind::Volume, size: 20 }
                                        }
                                    }
                                }

                                div { class: "mx-transport-center",
                                    if let Some(prev) = prev_name.clone() {
                                        button {
                                            id: "theatre-prev-btn",
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Previous in Playlist",
                                            aria_label: "Previous in playlist",
                                            onclick: move |_| on_select.call(prev.clone()),
                                            Icon { kind: IconKind::SkipBack, size: 24 }
                                        }
                                    } else {
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Rewind 10 seconds (J / ←)",
                                            aria_label: "Rewind 10 seconds",
                                            onclick: move |_| {
                                                spawn(async move {
                                                    let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.currentTime -= 10;");
                                                });
                                            },
                                            Icon { kind: IconKind::Rewind10, size: 24 }
                                        }
                                    }
                                    button {
                                        id: "theatre-play-btn",
                                        class: "play-pause-btn mx-play-btn is-playing",
                                        r#type: "button",
                                        title: "Play / Pause (Space)",
                                        aria_label: "Play or pause",
                                        onclick: move |_| {
                                            spawn(async move {
                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { if (v.paused) v.play(); else v.pause(); }");
                                            });
                                        },
                                        span { class: "play-icon", Icon { kind: IconKind::Play, size: 30 } }
                                        span { class: "pause-icon", Icon { kind: IconKind::Pause, size: 30 } }
                                    }
                                    if let Some(next) = next_name.clone() {
                                        button {
                                            id: "theatre-next-btn",
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Next in Playlist",
                                            aria_label: "Next in playlist",
                                            onclick: move |_| on_select.call(next.clone()),
                                            Icon { kind: IconKind::SkipForward, size: 24 }
                                        }
                                    } else {
                                        button {
                                            class: "mx-icon-btn",
                                            r#type: "button",
                                            title: "Forward 10 seconds (L / →)",
                                            aria_label: "Forward 10 seconds",
                                            onclick: move |_| {
                                                spawn(async move {
                                                    player_seek(10.0);
                                                });
                                            },
                                            Icon { kind: IconKind::Forward10, size: 24 }
                                        }
                                    }
                                }

                                div { class: "mx-transport-right",
                                    {
                                        let ar_cur = aspect_ratio();
                                        let ar_short: &str = match ar_cur.as_str() {
                                            "contain" => "Fit",
                                            "cover" => "Fill",
                                            "1.43" => "1.43",
                                            "1.90" => "1.90",
                                            "16:9" => "16:9",
                                            "4:3" => "4:3",
                                            "21:9" => "21:9",
                                            "2.39" => "2.39",
                                            _ => "Fit",
                                        };
                                        rsx! {
                                            button {
                                                class: if drawer() == Some("aspect") { "mx-decoder-chip mx-aspect-btn active" } else { "mx-decoder-chip mx-aspect-btn" },
                                                r#type: "button",
                                                style: "display: inline-flex; align-items: center; gap: 5px; width: auto; padding: 0 9px;",
                                                title: "Aspect Ratio & Live Preview (Fit, Fill, 1.43:1 IMAX, 1.90:1 IMAX, 16:9, 4:3, 21:9, 2.39:1 Scope)",
                                                aria_label: "Aspect ratio preview and selector, currently {aspect_ratio()}",
                                                onclick: move |_| {
                                                    if drawer() == Some("aspect") {
                                                        drawer.set(None);
                                                    } else {
                                                        drawer.set(Some("aspect"));
                                                    }
                                                },
                                                Icon { kind: IconKind::AspectRatio, size: 17 }
                                                span { "{ar_short}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
            } else if is_audio {
                        div { class: "player-audio-stage",
                            div { class: "audio-artwork",
                                Icon { kind: IconKind::Music, size: 42 }
                            }
                            p { class: "audio-title", "{filename}" }
                            audio {
                                key: "{url}",
                                src: "{url}",
                                controls: true,
                                autoplay: true,
                                class: "player-audio-bar",
                            }

                            // Audio EQ & Volume controls
                            div { class: "video-quick-controls-bar", style: "margin-top: 16px; border-radius: var(--radius-md);",
                                div { class: "volume-slider-group",
                                    Icon { kind: IconKind::Volume, size: 16 }
                                    input {
                                        class: "volume-boost-slider",
                                        r#type: "range",
                                        aria_label: "Audio volume level",
                                        min: "0",
                                        max: "200",
                                        step: "5",
                                        value: "{volume()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<f64>() {
                                                volume.set(val);
                                                spawn(async move {
                                                    set_player_volume(val as u32);
                                                });
                                            }
                                        },
                                    }
                                    span {
                                        class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                        if volume() > 100.0 {
                                            "{volume():.0}% Boost"
                                        } else {
                                            "{volume():.0}%"
                                        }
                                    }
                                }

                                button {
                                    class: "button secondary sm",
                                    onclick: move |_| drawer.set(Some("audio_eq")),
                                    Icon { kind: IconKind::Sliders, size: 14 }
                                    span { "Open Equalizer" }
                                }
                            }
                        }
                    } else if is_image {
                        {
                            let filter_css = match photo_filter() {
                                "vivid" => "contrast(1.14) saturate(1.22)",
                                "mono" => "grayscale(100%) contrast(1.08)",
                                "warm" => "sepia(24%) saturate(1.12) brightness(1.02)",
                                _ => "none",
                            };
                            let scale_x = if mirror_mode() { -zoom() } else { zoom() };
                            let scale_y = zoom();
                            let zoom_pct = (zoom() * 100.0).round() as i32;
                            let prev_img = prev_name.clone();
                            let next_img = next_name.clone();
                            let prev_img_stage = prev_name.clone();
                            let next_img_stage = next_name.clone();
                            let url_open = url.clone();

                            rsx! {
                                div { class: "photo-viewer-root",
                                    // Top Windows-11 Photos Style Action Bar
                                    div { class: "photo-top-bar",
                                        div { class: "photo-top-left",
                                            button {
                                                class: if photo_edit_open() { "photo-edit-pill active" } else { "photo-edit-pill" },
                                                title: "Quick Image Adjustments",
                                                aria_label: "Quick image adjustments",
                                                onclick: move |_| photo_edit_open.set(!photo_edit_open()),
                                                Icon { kind: IconKind::Edit, size: 15 }
                                                span { "Edit" }
                                            }
                                            button {
                                                class: "photo-tool-btn",
                                                title: "Rotate 90° (R)",
                                                aria_label: "Rotate 90 degrees",
                                                onclick: move |_| rotation.set((rotation() + 90) % 360),
                                                Icon { kind: IconKind::Rotate, size: 16 }
                                            }
                                            button {
                                                class: if mirror_mode() { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Flip Horizontal",
                                                aria_label: "Flip horizontal",
                                                onclick: move |_| mirror_mode.set(!mirror_mode()),
                                                Icon { kind: IconKind::FlipHorizontal, size: 16 }
                                            }
                                            a {
                                                class: "photo-tool-btn",
                                                href: "{url}",
                                                download: "{filename}",
                                                title: "Save / Download Image",
                                                aria_label: "Download image",
                                                Icon { kind: IconKind::Download, size: 16 }
                                            }
                                            button {
                                                class: "photo-tool-btn",
                                                title: "Print Image",
                                                aria_label: "Print image",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        print_page();
                                                    });
                                                },
                                                Icon { kind: IconKind::File, size: 16 }
                                            }
                                            button {
                                                class: if drawer() == Some("share") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Share Image",
                                                aria_label: "Share image",
                                                onclick: move |_| {
                                                    if drawer() == Some("share") { drawer.set(None); } else { drawer.set(Some("share")); }
                                                },
                                                Icon { kind: IconKind::Share, size: 16 }
                                            }
                                            button {
                                                class: "photo-tool-btn danger-btn",
                                                title: "Delete Image",
                                                aria_label: "Delete image",
                                                onclick: move |_| confirm_delete.set(true),
                                                Icon { kind: IconKind::Trash, size: 16 }
                                            }
                                        }

                                        div { class: "photo-top-center",
                                            span { class: "photo-title", title: "{filename}", "{filename}" }
                                        }

                                        div { class: "photo-top-right",
                                            if let Some(p) = prev_img {
                                                button {
                                                    class: "photo-tool-btn",
                                                    title: "Previous Image (Left Arrow)",
                                                    aria_label: "Previous image",
                                                    onclick: move |_| on_select.call(p.clone()),
                                                    Icon { kind: IconKind::SkipBack, size: 16 }
                                                }
                                            }
                                            if let Some(n) = next_img {
                                                button {
                                                    class: "photo-tool-btn",
                                                    title: "Next Image (Right Arrow)",
                                                    aria_label: "Next image",
                                                    onclick: move |_| on_select.call(n.clone()),
                                                    Icon { kind: IconKind::SkipForward, size: 16 }
                                                }
                                            }
                                            button {
                                                class: "photo-openwith-pill",
                                                title: "Open raw image in browser tab",
                                                aria_label: "Open raw image",
                                                onclick: move |_| {
                                                    let target = url_open.clone();
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("window.open({target:?}, '_blank');"));
                                                    });
                                                },
                                                span { "Open raw" }
                                                Icon { kind: IconKind::ArrowUpRight, size: 14 }
                                            }
                                            button {
                                                class: "photo-tool-btn close-btn",
                                                title: "Close Viewer (Esc)",
                                                aria_label: "Close viewer",
                                                onclick: move |_| on_close.call(()),
                                                Icon { kind: IconKind::Close, size: 16 }
                                            }
                                        }
                                    }

                                    // Optional Inline Adjust Ribbon (toggled via "Edit")
                                    if photo_edit_open() {
                                        div { class: "photo-adjust-strip",
                                            span { class: "adjust-label", "Filters:" }
                                            for &(fid, flabel) in &[("none", "Original"), ("vivid", "Vivid"), ("mono", "Monochrome"), ("warm", "Warm Film")] {
                                                button {
                                                    key: "{fid}",
                                                    class: if photo_filter() == fid { "adjust-pill active" } else { "adjust-pill" },
                                                    onclick: move |_| photo_filter.set(fid),
                                                    "{flabel}"
                                                }
                                            }
                                            span { class: "adjust-sep" }
                                            button {
                                                class: "adjust-pill",
                                                onclick: move |_| rotation.set((rotation() + 270) % 360),
                                                "Rotate -90°"
                                            }
                                            button {
                                                class: "adjust-pill",
                                                onclick: move |_| {
                                                    zoom.set(1.0);
                                                    rotation.set(0);
                                                    mirror_mode.set(false);
                                                    photo_filter.set("none");
                                                },
                                                "Reset All"
                                            }
                                        }
                                    }

                                    // Main Photo Canvas Stage
                                    div { class: "photo-stage",
                                        if let Some(p) = prev_img_stage {
                                            button {
                                                class: "photo-nav-overlay prev",
                                                title: "Previous Image",
                                                aria_label: "Previous image",
                                                onclick: move |_| on_select.call(p.clone()),
                                                Icon { kind: IconKind::ChevronLeft, size: 22 }
                                            }
                                        }

                                        img {
                                            id: "fastmojo-photo-img",
                                            key: "{url}",
                                            src: "{url}",
                                            alt: "{filename}",
                                            class: "photo-canvas-img",
                                            style: "transform: scale({scale_x}, {scale_y}) rotate({rotation}deg); filter: {filter_css};",
                                            onload: move |_| {
                                                let mut dims_sig = photo_dims.clone();
                                                spawn(async move {
                                                    let mut ev = document::eval("let im = document.getElementById('fastmojo-photo-img'); if (im && im.naturalWidth) dioxus.send(im.naturalWidth + ' × ' + im.naturalHeight);");
                                                    if let Ok(d) = ev.recv::<String>().await {
                                                        dims_sig.set(d);
                                                    }
                                                });
                                            },
                                        }

                                        if let Some(n) = next_img_stage {
                                            button {
                                                class: "photo-nav-overlay next",
                                                title: "Next Image",
                                                aria_label: "Next image",
                                                onclick: move |_| on_select.call(n.clone()),
                                                Icon { kind: IconKind::ChevronRight, size: 22 }
                                            }
                                        }
                                    }

                                    // Bottom Windows-11 Photos Style Status & Zoom Bar
                                    div { class: "photo-bottom-bar",
                                        div { class: "photo-bottom-left",
                                            button {
                                                class: if drawer() == Some("queue") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Toggle Library Filmstrip / Queue",
                                                aria_label: "Toggle queue",
                                                onclick: move |_| {
                                                    if drawer() == Some("queue") { drawer.set(None); } else { drawer.set(Some("queue")); }
                                                },
                                                Icon { kind: IconKind::Playlist, size: 16 }
                                            }
                                            button {
                                                class: if photo_slideshow() { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Advance / Slideshow Next",
                                                aria_label: if photo_slideshow() { "Pause slideshow" } else { "Start slideshow" },
                                                onclick: {
                                                    let s_next = slideshow_next.clone();
                                                    move |_| {
                                                        let active = !photo_slideshow();
                                                        photo_slideshow.set(active);
                                                        if active {
                                                            let next_opt = s_next.clone().or_else(|| queue.read().first().cloned());
                                                            let on_sel = on_select.clone();
                                                            let ss_sig = photo_slideshow.clone();
                                                            spawn(async move {
                                                                if let Some(nxt) = next_opt {
                                                                    let mut ev = document::eval("setTimeout(function(){ dioxus.send('tick'); }, 2500);");
                                                                    if ev.recv::<String>().await.is_ok() && ss_sig() {
                                                                        on_sel.call(nxt);
                                                                    }
                                                                }
                                                            });
                                                        }
                                                    }
                                                },
                                                if photo_slideshow() {
                                                    Icon { kind: IconKind::Pause, size: 15 }
                                                } else {
                                                    Icon { kind: IconKind::Play, size: 15 }
                                                }
                                            }

                                            div { class: "photo-meta-strip",
                                                span { class: "photo-meta-fmt", "{ext_badge_text}" }
                                                span { class: "photo-meta-sep" }
                                                span { class: "photo-meta-item", title: "Resolution",
                                                    Icon { kind: IconKind::AspectRatio, size: 14 }
                                                    span { "{photo_dims}" }
                                                }
                                                span { class: "photo-meta-sep" }
                                                span { class: "photo-meta-item", title: "File Size",
                                                    Icon { kind: IconKind::Save, size: 14 }
                                                    span { "{size_badge_text}" }
                                                }
                                            }
                                        }

                                        div { class: "photo-bottom-right",
                                            button {
                                                class: if drawer() == Some("info") { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "File Details",
                                                aria_label: "File details",
                                                onclick: move |_| {
                                                    if drawer() == Some("info") { drawer.set(None); } else { drawer.set(Some("info")); }
                                                },
                                                Icon { kind: IconKind::InfoCircle, size: 16 }
                                            }
                                            button {
                                                class: if (zoom() - 1.0).abs() < 0.01 { "photo-tool-btn active" } else { "photo-tool-btn" },
                                                title: "Reset Fit / 100%",
                                                aria_label: "Reset zoom",
                                                onclick: move |_| {
                                                    if (zoom() - 1.0).abs() < 0.01 {
                                                        zoom.set(0.8);
                                                    } else {
                                                        zoom.set(1.0);
                                                    }
                                                },
                                                Icon { kind: IconKind::AspectRatio, size: 16 }
                                            }

                                            select {
                                                class: "photo-zoom-select",
                                                title: "Select Zoom Level",
                                                aria_label: "Zoom level",
                                                value: "{zoom_pct}",
                                                onchange: move |e| {
                                                    if let Ok(pct) = e.value().parse::<f64>() {
                                                        zoom.set((pct / 100.0).clamp(0.25, 4.0));
                                                    }
                                                },
                                                option { value: "{zoom_pct}", "{zoom_pct}%" }
                                                for &preset in &[25, 50, 75, 100, 125, 150, 200, 300, 400] {
                                                    if preset != zoom_pct {
                                                        option { key: "{preset}", value: "{preset}", "{preset}%" }
                                                    }
                                                }
                                            }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Zoom Out",
                                                aria_label: "Zoom out",
                                                onclick: move |_| zoom.set((zoom() - 0.15).max(0.25)),
                                                Icon { kind: IconKind::ZoomOut, size: 16 }
                                            }

                                            input {
                                                class: "photo-zoom-slider",
                                                r#type: "range",
                                                aria_label: "Zoom slider",
                                                min: "25",
                                                max: "400",
                                                step: "5",
                                                value: "{zoom_pct}",
                                                oninput: move |e| {
                                                    if let Ok(pct) = e.value().parse::<f64>() {
                                                        zoom.set((pct / 100.0).clamp(0.25, 4.0));
                                                    }
                                                },
                                            }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Zoom In",
                                                aria_label: "Zoom in",
                                                onclick: move |_| zoom.set((zoom() + 0.15).min(4.0)),
                                                Icon { kind: IconKind::ZoomIn, size: 16 }
                                            }

                                            span { class: "photo-bar-divider" }

                                            button {
                                                class: "photo-tool-btn",
                                                title: "Toggle Fullscreen (F)",
                                                aria_label: if is_expanded() { "Exit fullscreen" } else { "Enter fullscreen" },
                                                onclick: move |_| {
                                                    let next = !is_expanded();
                                                    is_expanded.set(next);
                                                    spawn(async move {
                                                        let _ = document::eval(
                                                            "let el = document.getElementById('fastmojo-theatre-root');
                                                             if (el) {
                                                                 if (document.fullscreenElement) {
                                                                     document.exitFullscreen().catch(function(){});
                                                                     el.classList.remove('is-fullscreen');
                                                                 } else {
                                                                     el.requestFullscreen().catch(function(){});
                                                                     el.classList.add('is-fullscreen');
                                                                 }
                                                             }"
                                                        );
                                                    });
                                                },
                                                if is_expanded() {
                                                    Icon { kind: IconKind::Minimize, size: 16 }
                                                } else {
                                                    Icon { kind: IconKind::Maximize, size: 16 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

            // Graphical Aspect Ratio Comparison Modal
            if drawer() == Some("aspect") {
                div {
                    class: "player-drawer-backdrop aspect-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal aspect-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::AspectRatio, size: 18 }
                                span { "Aspect Ratio Preview" }
                            }
                            button {
                                class: "icon-button sm",
                                aria_label: "Close aspect ratio preview",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            p { class: "muted", "Compare your current video frame across all 8 aspect ratios and click any card to apply:" }
                            div { class: "aspect-compare-grid",
                                for (mode_id, title, coverage, box_style, img_fit) in [
                                    ("contain", "Fit (Original)", "100% Frame • 0 Crop", "width: 86%; height: 86%;", "contain"),
                                    ("cover", "Fill (Crop)", "100% Screen • Crop", "width: 100%; height: 100%;", "cover"),
                                    ("1.43", "1.43:1 IMAX", "~80% W × 100% H", "width: 80%; height: 100%;", "cover"),
                                    ("1.90", "1.90:1 IMAX", "100% W × ~92% H", "width: 100%; height: 92%;", "cover"),
                                    ("16:9", "16:9 Wide", "100% W × 100% H", "width: 100%; height: 100%;", "fill"),
                                    ("4:3", "4:3 Classic", "75% W × 100% H", "width: 75%; height: 100%;", "fill"),
                                    ("21:9", "21:9 Ultra", "100% W × ~76% H", "width: 100%; height: 76%;", "cover"),
                                    ("2.39", "2.39:1 Scope", "100% W × ~74% H", "width: 100%; height: 74%;", "cover"),
                                ] {
                                    {
                                        let is_cur = aspect_ratio() == mode_id;
                                        let m_str = mode_id.to_string();
                                        let frame_src = aspect_frame_url.read().clone();
                                        let inner_img_style = format!("width: 100%; height: 100%; object-fit: {img_fit};");
                                        rsx! {
                                            button {
                                                key: "ar-{mode_id}",
                                                class: if is_cur { "aspect-compare-card active" } else { "aspect-compare-card" },
                                                onclick: move |_| aspect_ratio.set(m_str.clone()),
                                                div { class: "aspect-preview-screen",
                                                    if !frame_src.is_empty() {
                                                        div {
                                                            style: "{box_style} overflow: hidden; display: flex; align-items: center; justify-content: center; border-radius: 3px; border: 1px solid rgba(147, 197, 253, 0.55);",
                                                            img {
                                                                src: "{frame_src}",
                                                                class: "aspect-preview-img",
                                                                style: "{inner_img_style}",
                                                                alt: "{title}",
                                                            }
                                                        }
                                                    } else {
                                                        div { class: "aspect-preview-video", style: "{box_style}",
                                                            span { "{mode_id}" }
                                                        }
                                                    }
                                                }
                                                strong { "{title}" }
                                                span { class: "muted", "{coverage}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Custom Seekbar Thumb & Road Theme Modal
            if drawer() == Some("seek_theme") {
                div {
                    class: "player-drawer-backdrop",
                    style: "align-items: flex-start; padding-top: 72px;",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "🏎️ Seekbar Thumb & Road Theme" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body stack-gap-sm",
                            label { class: "label", "Choose Seekbar Style" }
                            div { class: "format-grid",
                                for (tid, tlabel) in [
                                    ("circle", "● Circle"),
                                    ("bar", "▮ Vertical Bar"),
                                    ("f1", "🏎️ F1 Car + Road"),
                                    ("bus", "🚌 Bus + Road"),
                                    ("custom", "✨ Custom Sticker / Photo"),
                                ] {
                                    {
                                        let is_sel = seek_theme() == tid;
                                        let tid_s = tid.to_string();
                                        rsx! {
                                            button {
                                                key: "seek-{tid}",
                                                class: if is_sel { "format-chip selected" } else { "format-chip" },
                                                onclick: move |_| seek_theme.set(tid_s.clone()),
                                                "{tlabel}"
                                            }
                                        }
                                    }
                                }
                            }
                            if seek_theme() == "custom" {
                                div { class: "stack-gap-sm",
                                    label { class: "label", "Pick a Sticker or Upload Custom Photo" }
                                    div { class: "format-grid",
                                        for emoji in ["🚀", "⚡", "🎬", "🔥", "⭐", "🛸"] {
                                            {
                                                let em = emoji.to_string();
                                                rsx! {
                                                    button {
                                                        key: "em-{emoji}",
                                                        class: if !seek_custom_is_img() && seek_custom_src() == emoji { "format-chip selected" } else { "format-chip" },
                                                        onclick: move |_| {
                                                            seek_custom_is_img.set(false);
                                                            seek_custom_src.set(em.clone());
                                                        },
                                                        "{emoji}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    label {
                                        class: "button secondary sm",
                                        style: "cursor: pointer; width: fit-content;",
                                        r#for: "seek-custom-photo-input",
                                        "Upload Custom Photo / Sticker (.png, .jpg, .webp)"
                                    }
                                    input {
                                        id: "seek-custom-photo-input",
                                        r#type: "file",
                                        accept: "image/*",
                                        style: "display: none;",
                                        onchange: move |_| {
                                            spawn(async move {
                                                let mut ev = document::eval(
                                                    "const el = document.getElementById('seek-custom-photo-input');
                                                     if (el && el.files && el.files[0]) {
                                                         const r = new FileReader();
                                                         r.onload = function() { dioxus.send(r.result); };
                                                         r.readAsDataURL(el.files[0]);
                                                     }"
                                                );
                                                if let Ok(data_url) = ev.recv::<String>().await {
                                                    if !data_url.is_empty() {
                                                        seek_custom_is_img.set(true);
                                                        seek_custom_src.set(data_url);
                                                    }
                                                }
                                            });
                                        },
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Subtitles Drawer / Modal
            if drawer() == Some("subtitles") {
                div {
                    class: "mx-side-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "mx-side-sheet",
                        role: "dialog",
                        aria_modal: "true",
                        aria_label: "Subtitle settings",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "mx-side-header",
                            h4 { "Subtitle" }
                            button {
                                class: "mx-icon-btn",
                                r#type: "button",
                                aria_label: "Close subtitle panel",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 18 }
                            }
                        }

                        div { class: "mx-side-body",
                            label { class: "mx-sheet-row", r#for: "load-subtitles-input",
                                Icon { kind: IconKind::Folder, size: 20 }
                                span { "Open" }
                            }
                                input {
                                    class: "sr-only",
                                    id: "load-subtitles-input",
                                    r#type: "file",
                                    accept: ".srt,.vtt,.ass,.ssa,.smi,.sami,.lrc,text/plain",
                                    onchange: move |_| {
                                        spawn(async move {
                                            let mut eval = document::eval(r#"
                                                let el = document.getElementById("load-subtitles-input");
                                                if (el && el.files && el.files[0]) {
                                                    let file = el.files[0];
                                                    let ext = (file.name.split('.').pop() || '').toLowerCase();
                                                    let reader = new FileReader();
                                                    reader.onload = function(e) {
                                                        let raw = String(e.target.result || '').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
                                                        const fmtMs = (ms) => {
                                                            ms = Math.max(0, Math.round(ms));
                                                            const h = String(Math.floor(ms / 3600000)).padStart(2, '0');
                                                            const m = String(Math.floor((ms % 3600000) / 60000)).padStart(2, '0');
                                                            const s = String(Math.floor((ms % 60000) / 1000)).padStart(2, '0');
                                                            const r = String(ms % 1000).padStart(3, '0');
                                                            return `${h}:${m}:${s}.${r}`;
                                                        };
                                                        const assToVttTime = (t) => {
                                                            const m = t.trim().match(/^(\d+):(\d{2}):(\d{2})[.:](\d{1,3})$/);
                                                            if (!m) return null;
                                                            const h = m[1].padStart(2, '0');
                                                            const ms = m[4].length === 2 ? m[4] + '0' : m[4].padEnd(3, '0').slice(0, 3);
                                                            return `${h}:${m[2]}:${m[3]}.${ms}`;
                                                        };
                                                        let vtt = raw;
                                                        if (ext === 'vtt' || raw.trimStart().startsWith('WEBVTT')) {
                                                            vtt = raw.trimStart().startsWith('WEBVTT') ? raw : ('WEBVTT\n\n' + raw);
                                                        } else if (ext === 'ass' || ext === 'ssa') {
                                                            const cues = [];
                                                            let startIdx = 1, endIdx = 2, textIdx = 9, numFields = 10;
                                                            for (const line of raw.split('\n')) {
                                                                if (/^Format\s*:/i.test(line)) {
                                                                    const cols = line.slice(line.indexOf(':') + 1).split(',').map(c => c.trim().toLowerCase());
                                                                    if (cols.includes('start') && cols.includes('end') && cols.includes('text')) {
                                                                        startIdx = cols.indexOf('start');
                                                                        endIdx = cols.indexOf('end');
                                                                        textIdx = cols.indexOf('text');
                                                                        numFields = cols.length;
                                                                    }
                                                                } else if (/^Dialogue\s*:/i.test(line)) {
                                                                    const body = line.slice(line.indexOf(':') + 1);
                                                                    const parts = [];
                                                                    let cur = '', commas = 0;
                                                                    for (let i = 0; i < body.length; i++) {
                                                                        if (body[i] === ',' && commas < numFields - 1) {
                                                                            parts.push(cur); cur = ''; commas++;
                                                                        } else { cur += body[i]; }
                                                                    }
                                                                    parts.push(cur);
                                                                    const s = assToVttTime(parts[startIdx] || '');
                                                                    const en = assToVttTime(parts[endIdx] || '');
                                                                    const txt = (parts[textIdx] || '').replace(/\{[^}]*\}/g, '').replace(/\\N|\\n/g, '\n').replace(/\\h/g, ' ').trim();
                                                                    if (s && en && txt) cues.push(`${s} --> ${en}\n${txt}`);
                                                                }
                                                            }
                                                            vtt = 'WEBVTT\n\n' + cues.join('\n\n');
                                                        } else if (ext === 'smi' || ext === 'sami' || /<SAMI/i.test(raw)) {
                                                            const syncs = [];
                                                            const re = /<SYNC\s+Start\s*=\s*(\d+)[^>]*>([\s\S]*?)(?=<SYNC\s+Start\s*=|<\/BODY>|$)/gi;
                                                            let m;
                                                            while ((m = re.exec(raw)) !== null) {
                                                                const ms = parseInt(m[1], 10);
                                                                const txt = m[2]
                                                                    .replace(/<br\s*\/?>/gi, '\n')
                                                                    .replace(/<[^>]+>/g, '')
                                                                    .replace(/&nbsp;/gi, ' ')
                                                                    .replace(/&amp;/gi, '&')
                                                                    .replace(/&lt;/gi, '<')
                                                                    .replace(/&gt;/gi, '>')
                                                                    .replace(/&quot;/gi, '"')
                                                                    .trim();
                                                                syncs.push({ ms, txt });
                                                            }
                                                            const cues = [];
                                                            for (let i = 0; i < syncs.length; i++) {
                                                                if (!syncs[i].txt) continue;
                                                                const endMs = i + 1 < syncs.length ? syncs[i + 1].ms : syncs[i].ms + 4000;
                                                                if (endMs > syncs[i].ms) cues.push(`${fmtMs(syncs[i].ms)} --> ${fmtMs(endMs)}\n${syncs[i].txt}`);
                                                            }
                                                            vtt = 'WEBVTT\n\n' + cues.join('\n\n');
                                                        } else if (ext === 'lrc') {
                                                            const items = [];
                                                            for (const line of raw.split('\n')) {
                                                                const tags = [...line.matchAll(/\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]/g)];
                                                                if (!tags.length) continue;
                                                                const txt = line.replace(/\[[^\]]+\]/g, '').trim();
                                                                for (const t of tags) {
                                                                    const min = parseInt(t[1], 10), sec = parseInt(t[2], 10);
                                                                    const frac = t[3] ? (t[3].length === 2 ? parseInt(t[3], 10) * 10 : parseInt(t[3].padEnd(3, '0').slice(0, 3), 10)) : 0;
                                                                    items.push({ ms: min * 60000 + sec * 1000 + frac, txt });
                                                                }
                                                            }
                                                            items.sort((a, b) => a.ms - b.ms);
                                                            const cues = [];
                                                            for (let i = 0; i < items.length; i++) {
                                                                if (!items[i].txt) continue;
                                                                const endMs = i + 1 < items.length ? Math.max(items[i].ms + 500, items[i + 1].ms) : items[i].ms + 4000;
                                                                cues.push(`${fmtMs(items[i].ms)} --> ${fmtMs(endMs)}\n${items[i].txt}`);
                                                            }
                                                            vtt = 'WEBVTT\n\n' + cues.join('\n\n');
                                                        } else {
                                                            vtt = "WEBVTT\n\n" + raw.replace(/(\d{2}:\d{2}:\d{2}),(\d{3})/g, "$1.$2");
                                                        }
                                                        let blob = new Blob([vtt], { type: "text/vtt" });
                                                        let trackUrl = URL.createObjectURL(blob);
                                                        let v = document.querySelector('.player-video');
                                                        if (v) {
                                                            let old = v.querySelectorAll('track');
                                                            old.forEach(t => t.remove());
                                                            let track = document.createElement('track');
                                                            track.kind = 'subtitles';
                                                            track.label = file.name;
                                                            track.srclang = 'en';
                                                            track.src = trackUrl;
                                                            track.default = true;
                                                            v.appendChild(track);
                                                            if (track.track) track.track.mode = 'showing';
                                                        }
                                                        dioxus.send(file.name);
                                                    };
                                                    reader.readAsText(file);
                                                }
                                            "#);
                                            if let Ok(name) = eval.recv::<String>().await {
                                                sub_filename.set(Some(name));
                                                sub_visible.set(true);
                                                apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                            }
                                        });
                                    },
                                }

                            if !embedded_subtitles.read().is_empty() {
                                div { class: "stack-gap-sm", style: "margin-bottom: 10px;",
                                    span { class: "muted", style: "font-size: 0.78rem; padding: 0 4px;", "Built-in Video Subtitles" }
                                    for sub in embedded_subtitles.read().iter() {
                                        {
                                            let s_idx = sub.sub_index;
                                            let is_active = selected_sub_track() == Some(s_idx) && sub_visible();
                                            let title_lbl = if !sub.title.is_empty() {
                                                format!("{} ({})", sub.title, sub.language.to_uppercase())
                                            } else {
                                                format!("Subtitle {} — {} ({})", s_idx + 1, sub.language.to_uppercase(), sub.codec)
                                            };
                                            let vtt_url = if let Some(lid) = extract_local_stream_id(&url) {
                                                api.local_subtitle_vtt_url(&lid, s_idx)
                                            } else {
                                                api.media_subtitle_vtt_url(&filename, s_idx)
                                            };
                                            let lbl_for_track = title_lbl.clone();
                                            let srclang = if sub.language.is_empty() { "en".to_string() } else { sub.language.clone() };
                                            rsx! {
                                                label {
                                                    key: "emb-sub-{s_idx}",
                                                    class: "mx-sub-active-card",
                                                    input {
                                                        r#type: "checkbox",
                                                        checked: is_active,
                                                        onchange: move |e| {
                                                            let enable = e.checked();
                                                            if !enable {
                                                                selected_sub_track.set(None);
                                                                sub_visible.set(false);
                                                                spawn(async move {
                                                                    let _ = document::eval("let v = document.querySelector('.player-video'); if (v) v.querySelectorAll('track').forEach(t => { if (t.track) t.track.mode = 'disabled'; });");
                                                                });
                                                            } else {
                                                                selected_sub_track.set(Some(s_idx));
                                                                sub_filename.set(Some(lbl_for_track.clone()));
                                                                sub_visible.set(true);
                                                                let vurl_json = serde_json::to_string(&vtt_url).unwrap_or_else(|_| "\"\"".to_string());
                                                                let lbl_json = serde_json::to_string(&lbl_for_track).unwrap_or_else(|_| "\"Subtitles\"".to_string());
                                                                let lang_json = serde_json::to_string(&srclang).unwrap_or_else(|_| "\"en\"".to_string());
                                                                let sz = sub_size();
                                                                let col = sub_color();
                                                                let bg_op = sub_bg_opacity();
                                                                let outl = sub_outline();
                                                                let wt = sub_weight();
                                                                spawn(async move {
                                                                    let _ = document::eval(&format!(
                                                                        "(function(){{ \
                                                                            const v = document.querySelector('.player-video'); \
                                                                            if (!v) return; \
                                                                            v.querySelectorAll('track').forEach(t => t.remove()); \
                                                                            const t = document.createElement('track'); \
                                                                            t.kind = 'subtitles'; \
                                                                            t.label = {lbl_json}; \
                                                                            t.srclang = {lang_json}; \
                                                                            t.src = {vurl_json}; \
                                                                            t.default = true; \
                                                                            v.appendChild(t); \
                                                                            if (t.track) t.track.mode = 'showing'; \
                                                                        }})();"
                                                                    ));
                                                                    apply_sub_style(sz, col, bg_op, outl, wt);
                                                                });
                                                            }
                                                        },
                                                    }
                                                    span { class: "mx-sub-filename", "{title_lbl}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(sub_name) = sub_filename.read().clone() {
                                label { class: "mx-sub-active-card",
                                    input {
                                        r#type: "checkbox",
                                        checked: sub_visible(),
                                        aria_label: "Show loaded subtitle track",
                                        onchange: move |e| {
                                            let show = e.checked();
                                            sub_visible.set(show);
                                            let mode_js = if show { "showing" } else { "disabled" };
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "let v = document.querySelector('.player-video'); if (v) {{ v.querySelectorAll('track').forEach(t => {{ if (t.track) t.track.mode = '{mode_js}'; }}); }}"
                                                ));
                                            });
                                        },
                                    }
                                    span { class: "mx-sub-filename", "{sub_name}" }
                                }
                            }

                            button {
                                class: "mx-sheet-row mx-sheet-toggle",
                                r#type: "button",
                                aria_expanded: sub_settings_open(),
                                onclick: move |_| sub_settings_open.set(!sub_settings_open()),
                                span { class: "mx-sheet-row-left",
                                    Icon { kind: IconKind::Settings, size: 20 }
                                    span { "Settings" }
                                }
                                if sub_settings_open() {
                                    Icon { kind: IconKind::ChevronUp, size: 18 }
                                } else {
                                    Icon { kind: IconKind::ChevronDown, size: 18 }
                                }
                            }

                            if sub_settings_open() {
                                div { class: "mx-sub-settings-group",
                                    div { class: "mx-stepper-row",
                                        span { "Synchronization" }
                                        div { class: "mx-stepper",
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Decrease subtitle delay by 0.1 seconds",
                                                onclick: move |_| {
                                                    let n = (((sub_offset() - 0.1) * 10.0).round() / 10.0).max(-5.0);
                                                    sub_offset.set(n);
                                                    spawn(async move {
                                                        let _ = document::eval(&format!(
                                                            "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                        ));
                                                    });
                                                },
                                                Icon { kind: IconKind::Minus, size: 16 }
                                            }
                                            span { class: "mx-stepper-val", "{sub_offset():+0.1}s" }
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Increase subtitle delay by 0.1 seconds",
                                                onclick: move |_| {
                                                    let n = (((sub_offset() + 0.1) * 10.0).round() / 10.0).min(5.0);
                                                    sub_offset.set(n);
                                                    spawn(async move {
                                                        let _ = document::eval(&format!(
                                                            "if (window.__fastmojo_player && window.__fastmojo_player.setSubOffset) window.__fastmojo_player.setSubOffset({n});"
                                                        ));
                                                    });
                                                },
                                                Icon { kind: IconKind::Plus, size: 16 }
                                            }
                                        }
                                    }

                                    div { class: "mx-stepper-row",
                                        span { "Text size" }
                                        div { class: "mx-stepper",
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Decrease subtitle font size",
                                                onclick: move |_| {
                                                    let n = (sub_size() - 2).max(14);
                                                    sub_size.set(n);
                                                    apply_sub_style(n, sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                                },
                                                Icon { kind: IconKind::Minus, size: 16 }
                                            }
                                            span { class: "mx-stepper-val", "{sub_size()}px" }
                                            button {
                                                class: "mx-stepper-btn",
                                                r#type: "button",
                                                aria_label: "Increase subtitle font size",
                                                onclick: move |_| {
                                                    let n = (sub_size() + 2).min(40);
                                                    sub_size.set(n);
                                                    apply_sub_style(n, sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                                },
                                                Icon { kind: IconKind::Plus, size: 16 }
                                            }
                                        }
                                    }

                                    button {
                                        class: "mx-sheet-row mx-sheet-toggle",
                                        r#type: "button",
                                        aria_expanded: sub_custom_open(),
                                        onclick: move |_| sub_custom_open.set(!sub_custom_open()),
                                        span { "Customization" }
                                        if sub_custom_open() {
                                            Icon { kind: IconKind::ChevronUp, size: 16 }
                                        } else {
                                            Icon { kind: IconKind::ChevronDown, size: 16 }
                                        }
                                    }

                                    if sub_custom_open() {
                                        div { class: "mx-sub-custom-panel",
                            // Live Interactive Subtitle Preview
                            div {
                                div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 4px;",
                                    label { class: "label", style: "margin: 0;", "Live Subtitle Preview" }
                                    span { class: "sync-readout-pill", "{sub_size()}px • {sub_color()}" }
                                }
                                div { class: "sub-preview-stage",
                                    div {
                                        class: "sub-preview-text",
                                        style: "{preview_style}",
                                        "The journey of a thousand miles begins with a single step."
                                    }
                                }
                            }

                            // Font Size & Background Opacity (Grid row)
                            div { class: "sub-options-row",
                                div {
                                    div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 4px;",
                                        label { class: "label", style: "margin: 0;", "Font Size" }
                                        span { style: "font-size: 0.78rem; font-weight: 700; color: #93c5fd;", "{sub_size()}px" }
                                    }
                                    input {
                                        class: "input",
                                        r#type: "range",
                                        min: "14",
                                        max: "40",
                                        step: "1",
                                        value: "{sub_size()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<i32>() {
                                                sub_size.set(val);
                                                apply_sub_style(val, sub_color(), sub_bg_opacity(), sub_outline(), sub_weight());
                                            }
                                        },
                                    }
                                }
                                div {
                                    div { style: "display: flex; justify-content: space-between; align-items: center; margin-bottom: 4px;",
                                        label { class: "label", style: "margin: 0;", "Background Box Opacity" }
                                        span { style: "font-size: 0.78rem; font-weight: 700; color: #93c5fd;", "{sub_bg_opacity()}%" }
                                    }
                                    input {
                                        class: "input",
                                        r#type: "range",
                                        min: "0",
                                        max: "100",
                                        step: "5",
                                        value: "{sub_bg_opacity()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<i32>() {
                                                sub_bg_opacity.set(val);
                                                apply_sub_style(sub_size(), sub_color(), val, sub_outline(), sub_weight());
                                            }
                                        },
                                    }
                                }
                            }

                            // Subtitle Font Color Palette & Picker
                            div {
                                label { class: "label", style: "margin-bottom: 6px;", "Font Color" }
                                div { class: "sub-color-swatches",
                                    for &(color_hex, color_name) in &[
                                        ("#ffffff", "White"),
                                        ("#ffeb3b", "Cinema Yellow"),
                                        ("#00e5ff", "Cyan"),
                                        ("#69f0ae", "Mint"),
                                        ("#ff80ab", "Pink"),
                                        ("#ffd180", "Amber"),
                                    ] {
                                        button {
                                            key: "{color_hex}",
                                            class: if sub_color() == color_hex { "sub-color-swatch active" } else { "sub-color-swatch" },
                                            style: "background-color: {color_hex};",
                                            title: "{color_name} ({color_hex})",
                                            onclick: move |_| {
                                                let c = color_hex.to_string();
                                                sub_color.set(c.clone());
                                                apply_sub_style(sub_size(), c, sub_bg_opacity(), sub_outline(), sub_weight());
                                            },
                                        }
                                    }
                                    div { class: "sub-custom-color-btn",
                                        input {
                                            class: "sub-color-picker-native",
                                            r#type: "color",
                                            value: "{sub_color()}",
                                            onchange: move |e| {
                                                let c = e.value();
                                                sub_color.set(c.clone());
                                                apply_sub_style(sub_size(), c, sub_bg_opacity(), sub_outline(), sub_weight());
                                            },
                                        }
                                        span { "Custom" }
                                    }
                                }
                            }

                            // Text Outline / Stroke & Font Weight (Grid row)
                            div { class: "sub-options-row",
                                div {
                                    label { class: "label", style: "margin-bottom: 6px;", "Text Outline & Shadow" }
                                    div { class: "sync-button-group",
                                        for &(out_val, out_name) in &[
                                            ("shadow", "Drop Shadow"),
                                            ("outline", "Black Stroke"),
                                            ("glow", "Dark Glow"),
                                            ("none", "Flat"),
                                        ] {
                                            button {
                                                key: "{out_val}",
                                                class: if sub_outline() == out_val { "sync-pill active" } else { "sync-pill" },
                                                onclick: move |_| {
                                                    let o = out_val.to_string();
                                                    sub_outline.set(o.clone());
                                                    apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), o, sub_weight());
                                                },
                                                "{out_name}"
                                            }
                                        }
                                    }
                                }
                                div {
                                    label { class: "label", style: "margin-bottom: 6px;", "Font Weight" }
                                    div { class: "sync-button-group",
                                        for &(wt_val, wt_name) in &[
                                            ("normal", "Regular"),
                                            ("bold", "Bold"),
                                        ] {
                                            button {
                                                key: "{wt_val}",
                                                class: if sub_weight() == wt_val { "sync-pill active" } else { "sync-pill" },
                                                onclick: move |_| {
                                                    let w = wt_val.to_string();
                                                    sub_weight.set(w.clone());
                                                    apply_sub_style(sub_size(), sub_color(), sub_bg_opacity(), sub_outline(), w);
                                                },
                                                "{wt_name}"
                                            }
                                        }
                                    }
                                }
                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Image 3: Select Decoder Radio Dialog
            if drawer() == Some("decoder") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "mx-decoder-dialog",
                        role: "dialog",
                        aria_modal: "true",
                        aria_labelledby: "mx-decoder-heading",
                        onclick: move |e| e.stop_propagation(),
                        h3 { id: "mx-decoder-heading", class: "mx-decoder-title", "Select decoder" }
                        div { class: "mx-decoder-options", role: "radiogroup", aria_label: "Decoder mode",
                            for (code, label, desc) in [
                                ("HW", "HW decoder", "System hardware HTML5 playback"),
                                ("HW+", "HW+ decoder", "Adds contrast & clarity filter"),
                                ("SW", "SW decoder", "Standard compatibility mode"),
                            ] {
                                {
                                    let is_selected = hw_mode() == code;
                                    rsx! {
                                        button {
                                            key: "dec-{code}",
                                            class: if is_selected { "mx-radio-row selected" } else { "mx-radio-row" },
                                            r#type: "button",
                                            role: "radio",
                                            "aria-checked": if is_selected { "true" } else { "false" },
                                            onclick: move |_| {
                                                hw_mode.set(code);
                                                drawer.set(None);
                                            },
                                            span { class: "mx-radio-ring",
                                                if is_selected {
                                                    span { class: "mx-radio-dot" }
                                                }
                                            }
                                            span { class: "mx-radio-text",
                                                span { class: "mx-radio-label", "{label}" }
                                                span { class: "mx-radio-desc", "{desc}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        p { class: "mx-decoder-note",
                            "WebView plays via the OS HTML5 video decoder; HW+ applies an image enhancement filter."
                        }
                    }
                }
            }

            // Image 5 Overflow Menu Sheet (holds Cast, Movie Party, Seekbar Style, Queue, Trim, Info, Keys, Toggles)
            if drawer() == Some("overflow") {
                div {
                    class: "mx-side-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "mx-side-sheet",
                        role: "dialog",
                        aria_modal: "true",
                        aria_label: "More player options",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "mx-side-header",
                            h4 { "Options" }
                            button {
                                class: "mx-icon-btn",
                                r#type: "button",
                                aria_label: "Close options menu",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 18 }
                            }
                        }
                        div { class: "mx-side-body",
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("seek_theme")),
                                Icon { kind: IconKind::Sliders, size: 19 }
                                span { "Seekbar Style (Bar / F1 / Bus / Photo)" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("audio_eq")),
                                Icon { kind: IconKind::Volume, size: 19 }
                                span { "Audio, 200% Boost & EQ" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("aspect")),
                                Icon { kind: IconKind::AspectRatio, size: 19 }
                                span { "Aspect Ratio Preview" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("queue")),
                                Icon { kind: IconKind::Playlist, size: 19 }
                                span { "Queue ({queue.read().len()})" }
                            }
                            if !is_local {
                                button {
                                    class: if normal_cast_info.read().is_some() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                    r#type: "button",
                                    onclick: {
                                        let api = api.clone();
                                        let fn_cast = filename.clone();
                                        move |_| {
                                            drawer.set(Some("wireless_cast"));
                                            if normal_cast_info.read().is_none() {
                                                let api = api.clone();
                                                let fn_c = fn_cast.clone();
                                                normal_cast_busy.set(true);
                                                spawn(async move {
                                                    match api.enable_normal_stream(&fn_c).await {
                                                        Ok(res) => normal_cast_info.set(Some(res)),
                                                        Err(e) => toast.error(e),
                                                    }
                                                    normal_cast_busy.set(false);
                                                });
                                            }
                                        }
                                    },
                                    Icon { kind: IconKind::Cast, size: 19 }
                                    span { "Wireless Cast" }
                                }
                                button {
                                    class: if active_party.read().is_some() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                    r#type: "button",
                                    onclick: move |_| drawer.set(Some("movie_party")),
                                    Icon { kind: IconKind::Share, size: 19 }
                                    span {
                                        if let Some(p) = active_party.read().as_ref() {
                                            "Movie Party #{p.party_id}"
                                        } else {
                                            "Host Movie Party"
                                        }
                                    }
                                }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("trim")),
                                Icon { kind: IconKind::Scissors, size: 19 }
                                span { "Clip Trim" }
                            }
                            div { class: "mx-sheet-divider" }
                            button {
                                class: if repeat_mode() != "off" { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| {
                                    let nxt = match repeat_mode().as_str() {
                                        "off" => "all",
                                        "all" => "one",
                                        _ => "off",
                                    };
                                    repeat_mode.set(nxt.to_string());
                                },
                                Icon { kind: IconKind::Repeat, size: 19 }
                                span {
                                    match repeat_mode().as_str() {
                                        "all" => "Repeat: All",
                                        "one" => "Repeat: One",
                                        _ => "Repeat: Off",
                                    }
                                }
                            }
                            button {
                                class: if is_shuffle() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| is_shuffle.set(!is_shuffle()),
                                Icon { kind: IconKind::Shuffle, size: 19 }
                                span { if is_shuffle() { "Shuffle: On" } else { "Shuffle: Off" } }
                            }
                            button {
                                class: if mirror_mode() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| mirror_mode.set(!mirror_mode()),
                                Icon { kind: IconKind::FlipHorizontal, size: 19 }
                                span { if mirror_mode() { "Mirror: On" } else { "Mirror: Off" } }
                            }
                            button {
                                class: if night_mode() { "mx-sheet-row active" } else { "mx-sheet-row" },
                                r#type: "button",
                                onclick: move |_| night_mode.set(!night_mode()),
                                Icon { kind: IconKind::Moon, size: 19 }
                                span { if night_mode() { "Night Mode: On" } else { "Night Mode: Off" } }
                            }
                            div { class: "mx-sheet-divider" }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("details")),
                                Icon { kind: IconKind::InfoCircle, size: 19 }
                                span { "Media Info" }
                            }
                            button {
                                class: "mx-sheet-row",
                                r#type: "button",
                                onclick: move |_| drawer.set(Some("shortcuts")),
                                Icon { kind: IconKind::Keyboard, size: 19 }
                                span { "Keyboard Shortcuts" }
                            }
                        }
                    }
                }
            }

            // Audio Tracks & Equalizer Drawer / Modal
            if drawer() == Some("audio_eq") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::Sliders, size: 18 }
                                span { "Audio Controls & 5-Band Equalizer" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            // Built-In Audio Track Dropdown (DTS, Dolby Atmos E-AC3, AC3, TrueHD, AAC, FLAC, OPUS)
                            div { class: "stack-gap-sm",
                                label { class: "label", "Audio Track" }
                                if !audio_tracks.read().is_empty() {
                                    div { class: "stack-gap-sm",
                                        {
                                            let tracks_snapshot = audio_tracks.read().clone();
                                            let track_count = tracks_snapshot.len();
                                            let current_val = if is_muted() {
                                                "-1".to_string()
                                            } else {
                                                selected_audio_track()
                                                    .map(|i| i.to_string())
                                                    .unwrap_or_else(|| "0".to_string())
                                            };
                                            let vol_pct = volume();
                                            let is_html5_mode = html5_audio_tracks_mode();
                                            rsx! {
                                                select {
                                                    class: "field-input",
                                                    value: "{current_val}",
                                                    onchange: move |e| {
                                                        let val = e.value();
                                                        if val == "-1" {
                                                            is_muted.set(true);
                                                            spawn(async move {
                                                                let _ = document::eval(&format!(
                                                                    "let a = document.getElementById('theatre-alt-audio'); \
                                                                     if (window.__fastmojo_player && window.__fastmojo_player.syncAltAudio) {{ \
                                                                         window.__fastmojo_player.syncAltAudio(!!(a && a.getAttribute('src')), true, {vol_pct}); \
                                                                     }} else {{ \
                                                                         let v = document.querySelector('.player-video'); if (v) v.muted = true; \
                                                                     }}"
                                                                ));
                                                            });
                                                            toast.info("Audio disabled (muted)");
                                                        } else if let Ok(idx) = val.parse::<usize>() {
                                                            if is_html5_mode {
                                                                is_muted.set(false);
                                                                alt_audio_failed.set(false);
                                                                selected_audio_track.set(Some(idx));
                                                                spawn(async move {
                                                                    let _ = document::eval(&format!(
                                                                        "let v = document.querySelector('.player-video'); \
                                                                         if (v) {{ \
                                                                             v.muted = false; \
                                                                             if (v.audioTracks) {{ \
                                                                                 for (let i = 0; i < v.audioTracks.length; i++) {{ \
                                                                                     v.audioTracks[i].enabled = (i === {idx}); \
                                                                                 }} \
                                                                             }} \
                                                                         }}"
                                                                    ));
                                                                });
                                                            } else {
                                                                spawn(async move {
                                                                    let mut ev = document::eval(
                                                                        "try { \
                                                                            const v = document.querySelector('.player-video'); \
                                                                            dioxus.send(v && isFinite(v.currentTime) ? String(v.currentTime) : '0'); \
                                                                        } catch (_) { dioxus.send('0'); }"
                                                                    );
                                                                    let cur_pos = ev
                                                                        .recv::<String>()
                                                                        .await
                                                                        .ok()
                                                                        .and_then(|s| s.trim().parse::<f64>().ok())
                                                                        .unwrap_or(0.0)
                                                                        .max(0.0);
                                                                    is_muted.set(false);
                                                                    alt_audio_failed.set(false);
                                                                    alt_start_sec.set(cur_pos);
                                                                    alt_stream_nonce.set(alt_stream_nonce() + 1);
                                                                    selected_audio_track.set(Some(idx));
                                                                });
                                                            }
                                                            toast.success(format!("Switched to Audio Track {}", idx + 1));
                                                        }
                                                    },
                                                    for tr in tracks_snapshot.iter() {
                                                        {
                                                            let idx = tr.audio_index;
                                                            let ch_lbl = match tr.channels {
                                                                8 => " 7.1".to_string(),
                                                                6 => " 5.1".to_string(),
                                                                2 => " 2.0".to_string(),
                                                                c if c > 0 => format!(" {c}ch"),
                                                                _ => String::new(),
                                                            };
                                                            let kbps = tr
                                                                .bit_rate
                                                                .map(|b| format!(" · {} kbps", b / 1000))
                                                                .unwrap_or_default();
                                                            let lang_lbl = if tr.language.trim().is_empty() {
                                                                "UND".to_string()
                                                            } else {
                                                                tr.language.trim().to_uppercase()
                                                            };
                                                            let codec_lbl = tr.codec.trim().to_uppercase();
                                                            let opt_label = if tr.title.trim().is_empty() {
                                                                format!(
                                                                    "Track {} · {lang_lbl} [{codec_lbl}{ch_lbl}{kbps}]",
                                                                    idx + 1
                                                                )
                                                            } else {
                                                                format!(
                                                                    "Track {} · {lang_lbl} — {} [{codec_lbl}{ch_lbl}{kbps}]",
                                                                    idx + 1,
                                                                    tr.title.trim()
                                                                )
                                                            };
                                                            rsx! {
                                                                option {
                                                                    key: "eq-aud-opt-{idx}",
                                                                    value: "{idx}",
                                                                    "{opt_label}"
                                                                }
                                                            }
                                                        }
                                                    }
                                                    option { value: "-1", "Disable (Mute Audio)" }
                                                }
                                                span { class: "muted",
                                                    "Detected {track_count} track(s) · Supports DTS, Dolby Atmos (E-AC3), AC3, TrueHD, AAC, FLAC, OPUS"
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    div { class: "transfer-alert info",
                                        span { "No selectable audio tracks found for this stream yet (open files via Play Local / Folders for full DTS & Dolby Atmos MKV track switching, or open in Native Player). " }
                                        button {
                                            class: "button primary sm",
                                            r#type: "button",
                                            style: "margin-top: 6px;",
                                            onclick: move |_| {
                                                drawer.set(None);
                                                spawn(async move {
                                                    let mut ev = document::eval(
                                                        "try { \
                                                            const v = document.querySelector('.player-video'); \
                                                            const rawSrc = v ? (v.currentSrc || v.src || '') : ''; \
                                                            const pos = v ? (v.currentTime || 0) : 0; \
                                                            const msg = JSON.stringify({ type: 'native_player_open', url: rawSrc, positionSec: pos }); \
                                                            if (window.FastMojoNative && rawSrc) { if (v) v.pause(); window.FastMojoNative.postMessage(msg); dioxus.send('OK'); return; } \
                                                            if (window.ipc && window.ipc.postMessage && rawSrc) { if (v) v.pause(); window.ipc.postMessage(msg); dioxus.send('OK'); return; } \
                                                            dioxus.send('WEB'); \
                                                        } catch (_) { dioxus.send('ERR'); }"
                                                    );
                                                    if let Ok("OK") = ev.recv::<String>().await.as_deref() {
                                                        toast.success("Launched Native Player");
                                                    } else {
                                                        toast.info("Open video via Play Local / Folders in the app or use the Native button");
                                                    }
                                                });
                                            },
                                            "Open in Native Player (ExoPlayer / libmpv)"
                                        }
                                    }
                                }
                            }

                            // 200% Super-Boost Readout
                            div {
                                label { class: "label", "Master Output Volume (Up to 200% Super-Boost)" }
                                div { class: "volume-slider-group", style: "width: 100%;",
                                    Icon { kind: IconKind::Volume, size: 18 }
                                    input {
                                        class: "volume-boost-slider",
                                        style: "flex: 1;",
                                        r#type: "range",
                                        min: "0",
                                        max: "200",
                                        step: "5",
                                        value: "{volume()}",
                                        oninput: move |e| {
                                            if let Ok(val) = e.value().parse::<f64>() {
                                                volume.set(val);
                                                spawn(async move {
                                                    set_player_volume(val as u32);
                                                });
                                            }
                                        },
                                    }
                                    span {
                                        class: if volume() > 100.0 { "volume-readout is-boosted" } else { "volume-readout" },
                                        style: "font-size: 0.95rem;",
                                        if volume() > 100.0 {
                                            "{volume():.0}% BOOST"
                                        } else {
                                            "{volume():.0}%"
                                        }
                                    }
                                }
                            }

                            // Audio Delay Synchronization
                            div {
                                label { class: "label", "Audio Delay / Lip-Sync Adjustment" }
                                div { class: "sync-button-group",
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() - 0.25).max(0.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "-250ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() - 0.05).max(0.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "-50ms"
                                    }
                                    span { class: "sync-readout-pill", "{audio_delay():.2}s" }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() + 0.05).min(5.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "+50ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            let next = (audio_delay() + 0.25).min(5.0);
                                            audio_delay.set(next);
                                            spawn(async move {
                                                let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay({next});"));
                                            });
                                        },
                                        "+250ms"
                                    }
                                    button {
                                        class: "sync-pill",
                                        onclick: move |_| {
                                            audio_delay.set(0.0);
                                            spawn(async move {
                                                let _ = document::eval("if (window.__fastmojo_player) window.__fastmojo_player.setAudioDelay(0);");
                                            });
                                        },
                                        "Sync (0s)"
                                    }
                                }
                            }

                            // Equalizer Presets
                            div {
                                label { class: "label", "Equalizer Presets" }
                                div { class: "filee-format-pills",
                                    for &(key, label_str) in &[
                                        ("flat", "Flat"),
                                        ("bass_boost", "Bass Boost"),
                                        ("vocal", "Vocal / Dialogue"),
                                        ("cinema", "Cinema Theatre"),
                                        ("rock", "Rock"),
                                        ("treble_boost", "Treble Boost"),
                                    ] {
                                        button {
                                            key: "{key}",
                                            class: if eq_preset() == key { "filee-pill active" } else { "filee-pill" },
                                            onclick: move |_| {
                                                eq_preset.set(key);
                                                spawn(async move {
                                                    let _ = document::eval(&format!("if (window.__fastmojo_player) window.__fastmojo_player.setEqPreset('{key}');"));
                                                });
                                            },
                                            "{label_str}"
                                        }
                                    }
                                }
                            }

                            // 5-Band Equalizer Sliders
                            div {
                                label { class: "label", "5-Band Graphic Equalizer (dB)" }
                                div { style: "display: flex; flex-direction: column; gap: 10px;",
                                    EqBandSlider { label: "60 Hz", min: -12.0, max: 12.0, band_idx: 0, val: eq_band_bass }
                                    EqBandSlider { label: "250 Hz", min: -12.0, max: 12.0, band_idx: 1, val: eq_band_low_mid }
                                    EqBandSlider { label: "1 kHz", min: -12.0, max: 12.0, band_idx: 2, val: eq_band_mid }
                                    EqBandSlider { label: "4 kHz", min: -12.0, max: 12.0, band_idx: 3, val: eq_band_high_mid }
                                    EqBandSlider { label: "12 kHz", min: -12.0, max: 12.0, band_idx: 4, val: eq_band_treble }
                                }
                            }
                        }
                    }
                }
            }

            // Lossless FFmpeg Clip Trim Modal
            if drawer() == Some("trim") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "✂️ Lossless Clip Trim (FFmpeg)" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            if item.is_local {
                                p { class: "status-text",
                                    "Zero-upload local streams live in browser memory only. Upload the file to the server library first to trim with FFmpeg."
                                }
                            } else {
                                div { class: "trim-grid",
                                    div { class: "pdf-field",
                                        label { class: "label", "In Point (sec)" }
                                        div { class: "pdf-inline-row",
                                            input {
                                                class: "input xs",
                                                r#type: "number",
                                                step: "0.1",
                                                min: "0",
                                                value: "{trim_start():.1}",
                                                oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { trim_start.set(v.max(0.0)); },
                                            }
                                            button {
                                                class: "button secondary sm",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        let mut ev = document::eval(
                                                            "const el = document.querySelector('.player-video, .player-audio-bar');
                                                             dioxus.send(el ? el.currentTime : null);"
                                                        );
                                                        if let Ok(Some(t)) = ev.recv::<Option<f64>>().await {
                                                            trim_start.set((t * 10.0).round() / 10.0);
                                                        }
                                                    });
                                                },
                                                "Set In (Now)"
                                            }
                                        }
                                    }
                                    div { class: "pdf-field",
                                        label { class: "label", "Out Point (sec)" }
                                        div { class: "pdf-inline-row",
                                            input {
                                                class: "input xs",
                                                r#type: "number",
                                                step: "0.1",
                                                min: "0.1",
                                                value: "{trim_end():.1}",
                                                oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { trim_end.set(v.max(0.1)); },
                                            }
                                            button {
                                                class: "button secondary sm",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        let mut ev = document::eval(
                                                            "const el = document.querySelector('.player-video, .player-audio-bar');
                                                             dioxus.send(el ? el.currentTime : null);"
                                                        );
                                                        if let Ok(Some(t)) = ev.recv::<Option<f64>>().await {
                                                            trim_end.set((t * 10.0).round() / 10.0);
                                                        }
                                                    });
                                                },
                                                "Set Out (Now)"
                                            }
                                        }
                                    }
                                }
                                div { class: "pdf-field", style: "margin-top: 10px;",
                                    label { class: "label", "Clip Filename (Optional)" }
                                    input {
                                        class: "input xs",
                                        placeholder: "Auto-named from timestamps",
                                        value: "{trim_name}",
                                        oninput: move |e| trim_name.set(e.value()),
                                    }
                                }
                                div { class: "pdf-inline-row", style: "margin-top: 12px;",
                                    button {
                                        class: "button primary sm",
                                        disabled: trim_busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let fname = filename.clone();
                                            let src_url = url.clone();
                                            let ts = toast.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let fname = fname.clone();
                                                let area = if src_url.contains("/api/convert/download/") { "converted" } else { "uploads" };
                                                let s = trim_start();
                                                let e = trim_end();
                                                let outn = trim_name();
                                                let mut ts = ts.clone();
                                                trim_busy.set(true);
                                                spawn(async move {
                                                    match api.trim_media(&fname, area, s, e, &outn).await {
                                                        Ok(res) if res.success => {
                                                            let out = res.filename.unwrap_or_default();
                                                            trim_result.set(Some(out.clone()));
                                                            ts.success(format!("Exported clip: {out}"));
                                                        }
                                                        Ok(res) => ts.error(res.error.unwrap_or_else(|| "Trim failed".to_string())),
                                                        Err(err) => ts.error(err),
                                                    }
                                                    trim_busy.set(false);
                                                });
                                            }
                                        },
                                        Icon { kind: IconKind::Split, size: 14 }
                                        span { if trim_busy() { "Trimming…" } else { "Export Lossless Clip" } }
                                    }
                                    if let Some(ref clip_name) = *trim_result.read() {
                                        a {
                                            class: "dl-btn button sm",
                                            href: "{api.convert_download_url(clip_name)}",
                                            download: "{clip_name}",
                                            Icon { kind: IconKind::Download, size: 14 }
                                            span { "Download {clip_name}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Keyboard Shortcuts Modal
            if drawer() == Some("shortcuts") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "âŒ¨ï¸ Keyboard Shortcuts" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            table { class: "shortcuts-table",
                                tbody {
                                    tr { td { kbd { "Space" } } td { "Play / Pause" } }
                                    tr { td { kbd { "â†" } " / " kbd { "â†’" } } td { "Seek Â±5 seconds" } }
                                    tr { td { kbd { "J" } " / " kbd { "L" } } td { "Seek ±10 seconds" } }
                                    tr { td { kbd { "↑" } " / " kbd { "↓" } } td { "Volume Up / Down (up to 200%)" } }
                                    tr { td { kbd { "M" } } td { "Mute / Unmute" } }
                                    tr { td { kbd { "F" } } td { "Toggle Fullscreen" } }
                                    tr { td { kbd { "S" } } td { "Capture High-Res Screenshot" } }
                                    tr { td { kbd { "K" } } td { "Screen Lock / Unlock (Kid Lock)" } }
                                    tr { td { kbd { "N" } } td { "Night Mode Eye Comfort Filter" } }
                                    tr { td { kbd { "R" } } td { "Rotate Screen 90°" } }
                                    tr { td { kbd { "Esc" } } td { "Close Player / Close Panels" } }
                                }
                            }
                        }
                    }
                }
            }

            // File & Stream Details Modal (Frosted Glass Inspector)
            if drawer() == Some("details") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { "â„¹ï¸ Stream & File Details" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            div { style: "display: grid; grid-template-columns: 140px 1fr; gap: 14px 16px; font-size: 0.92rem; align-items: center;",
                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "File Name:" }
                                span { style: "word-break: break-all; font-weight: 700; color: #fff;", "{filename}" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Playback Source:" }
                                span {
                                    if is_local {
                                        span { class: "stream-tag-minimal", "● Direct Local Disk (0 upload, 0 latency)" }
                                    } else {
                                        span { class: "stream-tag-server",
                                        Icon { kind: IconKind::Server, size: 14 }
                                        span { " Workspace Cloud Storage" }
                                    }
                                    }
                                }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Aspect Ratio:" }
                                span { style: "color: #fff;", "📐 {aspect_ratio()}" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Decoder Mode:" }
                                span { style: "color: #fff;", "{hw_mode()} (System HTML5 Decoder)" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Audio Boost:" }
                                span { style: "color: #fff;", "🔊 {volume():.0}% (Web Audio GainNode)" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Lip-Sync Delay:" }
                                span { style: "color: #fff;", "⏱️ {audio_delay():.2}s Delay Offset" }

                                span { style: "color: rgba(255,255,255,0.7); font-weight: 600;", "Equalizer Preset:" }
                                span { style: "color: #fff;", "🎛️ {eq_preset().to_uppercase()} Active" }
                            }
                        }
                    }
                }
            }

            // Naturalistic Media Info Sheet — slide-up panel beneath the photo/video
            if drawer() == Some("info") {
                {
                    let location_display = item.path.clone().unwrap_or_else(|| {
                        if is_local {
                            format!("Local device • {filename}")
                        } else {
                            url.clone()
                        }
                    });
                    let location_text = if item.path.is_some() {
                        location_display.clone()
                    } else {
                        "No location information".to_string()
                    };
                    let folder_path = item.path.clone().and_then(|p| {
                        let sep = if p.contains('\\') { '\\' } else { '/' };
                        p.rsplit_once(sep).map(|(d, _)| d.to_string())
                    });
                    let folder_name = folder_path
                        .clone()
                        .and_then(|p| p.rsplit_once(|c: char| c == '\\' || c == '/').map(|(_, leaf)| leaf.to_string()))
                        .unwrap_or_else(|| "Album".to_string());
                    let loc_copy = location_display.clone();
                    let url_copy = url.clone();
                    let fn_del = filename.clone();
                    let dur_text = match *video_duration.read() {
                        Some(s) => format_duration(s),
                        None => "—".to_string(),
                    };
                    let dpi_badge = item.dpi.map(|d| format!("{d} dpi"));
                    let bit_badge = item.bit_depth.map(|b| format!("{b} bit"));
                    let (stat_label1, stat_val1, stat_label2, stat_val2) = if is_video {
                        ("Duration", dur_text.clone(), "Format", ext_badge_text.clone())
                    } else {
                        ("Resolution", (*photo_dims.read()).clone(), "Format", ext_badge_text.clone())
                    };

                    rsx! {
                        div {
                            class: "gv-info-sheet",
                            onclick: move |_| drawer.set(None),
                            div {
                                class: "gv-info-sheet-wrap",
                                onclick: move |e| e.stop_propagation(),

                                // Header block: date · filename · location
                                div { class: "gv-info-sheet-header",
                                    p { class: "gv-info-sheet-date",
                                        if !photo_time_str.read().is_empty() {
                                            "{photo_date_str} at {photo_time_str}"
                                        } else {
                                            "{photo_date_str}"
                                        }
                                    }
                                    h1 { class: "gv-info-sheet-name", "{filename}" }
                                    p { class: "gv-info-sheet-location", "{location_text}" }
                                }

                                // Specs block: dimensions, size, dpi, bit depth, format
                                div { class: "gv-info-specs",
                                    div { class: "gv-info-specs-row",
                                        div { class: "gv-info-specs-icon", Icon { kind: IconKind::AspectRatio, size: 16 } }
                                        div { class: "gv-info-specs-text", "{photo_dims}" }
                                    }
                                    div { class: "gv-info-specs-row",
                                        div { class: "gv-info-specs-icon", Icon { kind: IconKind::Save, size: 16 } }
                                        div { class: "gv-info-specs-text", "{size_badge_text}" }
                                    }
                                    if let Some(d) = dpi_badge {
                                        div { class: "gv-info-specs-row",
                                            div { class: "gv-info-specs-icon", Icon { kind: IconKind::Image, size: 16 } }
                                            div { class: "gv-info-specs-text", "{d}" }
                                        }
                                    }
                                    if let Some(b) = bit_badge {
                                        div { class: "gv-info-specs-row",
                                            div { class: "gv-info-specs-icon", Icon { kind: IconKind::Image, size: 16 } }
                                            div { class: "gv-info-specs-text", "{b}" }
                                        }
                                    }
                                    div { class: "gv-info-specs-row",
                                        div { class: "gv-info-specs-icon", Icon { kind: IconKind::Image, size: 16 } }
                                        div { class: "gv-info-specs-text", "{ext_badge_text}" }
                                    }
                                }

                                // Stat pill: Duration | Format (video) / Resolution | Format (photo)
                                div { class: "gv-info-stat-pill",
                                    span { class: "gv-stat-label", "{stat_label1}" }
                                    span { "{stat_val1}" }
                                    span { class: "gv-stat-label", "{stat_label2}" }
                                    span { "{stat_val2}" }
                                }

                                div { class: "gv-info-hairline" }

                                // Tappable navigation rows: folder · album
                                div { class: "gv-info-nav-row",
                                    onclick: move |_| {
                                        let p = loc_copy.clone();
                                        spawn(async move {
                                            let _ = document::eval(&format!(
                                                "navigator.clipboard && navigator.clipboard.writeText({p:?}).catch(function(){{}});"
                                            ));
                                        });
                                        toast.success("Location copied");
                                    },
                                    div { class: "gv-info-nav-icon", Icon { kind: IconKind::Folder, size: 16 } }
                                    div { class: "gv-info-nav-text",
                                        if let Some(fp) = &folder_path { "{fp}" } else { "This device" }
                                    }
                                    div { class: "gv-info-nav-chevron", Icon { kind: IconKind::ChevronRight, size: 14 } }
                                }
                                div { class: "gv-info-nav-row",
                                    onclick: move |_| {
                                        toast.info("Opening \"{folder_name}\" album");
                                    },
                                    div { class: "gv-info-nav-icon", Icon { kind: IconKind::Image, size: 16 } }
                                    div { class: "gv-info-nav-text", "From \"{folder_name}\" album" }
                                    div { class: "gv-info-nav-chevron", Icon { kind: IconKind::ChevronRight, size: 14 } }
                                }

                                div { class: "gv-info-hairline" }

                                // Active bottom bar: share · favorites/edit/delete pill · info (i)
                                div { class: "gv-info-actions",
                                    button {
                                        class: "gv-info-btn",
                                        title: "Share",
                                        onclick: move |_| {
                                            let u = url_copy.clone();
                                            spawn(async move {
                                                let _ = document::eval(&format!(
                                                    "navigator.clipboard && navigator.clipboard.writeText({u:?}).catch(function(){{}});"
                                                ));
                                            });
                                            drawer.set(None);
                                            toast.success("Link copied");
                                        },
                                        Icon { kind: IconKind::Share, size: 18 }
                                    }
                                    div { class: "gv-info-pill",
                                        div { class: "gv-pill-item",
                                            title: "Add to favorites",
                                            onclick: move |_| {
                                                drawer.set(None);
                                                toast.success("Added to Favorites");
                                            },
                                            "♡"
                                        }
                                        div { class: "gv-pill-item",
                                            title: "Open in editor",
                                            onclick: move |_| {
                                                photo_edit_open.set(true);
                                                drawer.set(None);
                                            },
                                            Icon { kind: IconKind::Edit, size: 16 }
                                        }
                                        div { class: "gv-pill-item",
                                            title: "Delete file",
                                            onclick: move |_| {
                                                drawer.set(None);
                                                on_delete.call(fn_del.clone());
                                            },
                                            Icon { kind: IconKind::Trash, size: 16 }
                                        }
                                    }
                                    button {
                                        class: "gv-info-btn active",
                                        title: "Info",
                                        onclick: move |_| drawer.set(None),
                                        Icon { kind: IconKind::InfoCircle, size: 18 }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Drawers & Modals
            if drawer() == Some("wireless_cast") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal party-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::ArrowUpRight, size: 17 }
                                span { "Cast to Device" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            if normal_cast_busy() {
                                p { class: "muted", "Checking Wi-Fi stream & nearby renderers…" }
                            } else {
                                p { class: "muted", style: "margin-top: 0;",
                                    "Find a TV or wireless display on your Wi-Fi and start playing directly (no QR/OTP required). Use Movie Party when you want QR or 6-digit OTP access control."
                                }
                                div { class: "party-actions-row",
                                    button {
                                        class: "button primary sm",
                                        onclick: move |_| {
                                            let mut toast = toast;
                                            spawn(async move {
                                                let mut ev = document::eval(
                                                    r#"(async function() {
                                                        try {
                                                            const v = document.querySelector('.player-video');
                                                            if (v && v.remote && typeof v.remote.prompt === 'function') {
                                                                await v.remote.prompt();
                                                                dioxus.send('OK');
                                                            } else {
                                                                dioxus.send('NO_REMOTE');
                                                            }
                                                        } catch (_) {
                                                            dioxus.send('CANCEL');
                                                        }
                                                    })();"#
                                                );
                                                match ev.recv::<String>().await.as_deref() {
                                                    Ok("OK") => toast.success("Connected to nearby display"),
                                                    Ok("NO_REMOTE") => toast.info("No wireless renderer found in this window — copy the stream link below on your TV/phone browser, or press Win+K on Windows."),
                                                    _ => {}
                                                }
                                            });
                                        },
                                        "Find Nearby Device"
                                    }
                                    button {
                                        class: if projector_mode() { "button primary sm" } else { "button secondary sm" },
                                        onclick: {
                                            let api = api.clone();
                                            move |_| {
                                                let next = !projector_mode();
                                                let api = api.clone();
                                                projector_mode.set(next);
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "let v = document.querySelector('.player-video'); if (v) {{ v.muted = {next}; v.style.opacity = {}; }}",
                                                        if next { "'0.06'" } else { "'1'" }
                                                    ));
                                                    let _ = api.set_projector_mode(next).await;
                                                });
                                            }
                                        },
                                        if projector_mode() { "Projector Silent: ON" } else { "Projector Silent" }
                                    }
                                    if normal_cast_info.read().is_some() {
                                        button {
                                            class: "button danger sm",
                                            onclick: {
                                                let api = api.clone();
                                                let fn_stop = filename.clone();
                                                move |_| {
                                                    let api = api.clone();
                                                    let fn_s = fn_stop.clone();
                                                    normal_cast_info.set(None);
                                                    projector_mode.set(false);
                                                    drawer.set(None);
                                                    spawn(async move {
                                                        let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                        let _ = api.disable_normal_stream(&fn_s).await;
                                                        let _ = api.set_projector_mode(false).await;
                                                    });
                                                    toast.info("Casting stopped");
                                                }
                                            },
                                            "Stop Casting"
                                        }
                                    }
                                }
                                if let Some(cast) = normal_cast_info.read().clone() {
                                    div { class: "party-link-box", style: "margin-top: 12px;",
                                        code { "{cast.watch_url}" }
                                        button {
                                            class: "button secondary sm",
                                            onclick: {
                                                let u = cast.watch_url.clone();
                                                move |_| {
                                                    let u = u.clone();
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("navigator.clipboard && navigator.clipboard.writeText({u:?}).catch(function(){{}});"));
                                                    });
                                                    toast.success("Stream URL copied");
                                                }
                                            },
                                            "Copy Link"
                                        }
                                    }
                                    p { class: "muted", style: "font-size: 0.78rem; margin-top: 6px;",
                                        "Direct Wi-Fi link — open on any Smart TV or phone browser on the same network (no sign-in)."
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if drawer() == Some("movie_party") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal party-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                span { class: "live-dot-red" }
                                span { "Movie Party" }
                            }
                            button {
                                class: "icon-button sm",
                                onclick: move |_| drawer.set(None),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        div { class: "player-drawer-body",
                            if let Some(party) = active_party.read().clone() {
                                {
                                    let rem = party_join_rem();
                                    let mins = rem / 60;
                                    let secs = rem % 60;
                                    let is_qr = party_auth_mode() == "qr";
                                    let share_url = if is_qr { party.qr_url.clone() } else { party.otp_url.clone() };
                                    let invite_text = if is_qr {
                                        format!("Join my FastMojoApp Movie Party for {} (5-min link): {}", party.filename, party.qr_url)
                                    } else {
                                        format!("Join my FastMojoApp Movie Party for {}: {}  |  6-digit OTP (5-min validity): {}", party.filename, party.otp_url, party.otp)
                                    };
                                    let wa_href = format!("https://wa.me/?text={}", crate::api::encode_uri_component(&invite_text));
                                    let tg_href = format!(
                                        "https://t.me/share/url?url={}&text={}",
                                        crate::api::encode_uri_component(&share_url),
                                        crate::api::encode_uri_component(&invite_text)
                                    );
                                    let arattai_txt = invite_text.clone();
                                    let arattai_url = share_url.clone();
                                    let copy_txt = invite_text.clone();
                                    let api_mode = api.clone();
                                    let pid_mode = party.party_id.clone();
                                    let hsec_mode = party.host_secret.clone();

                                    rsx! {
                                        div { class: "party-status-strip",
                                            span { class: "party-id-pill", "Room #{party.party_id}" }
                                            span { class: "party-timer-pill",
                                                if rem > 0 { "Join valid {mins:02}:{secs:02}" } else { "Join window closed (watching continues)" }
                                            }
                                            span { class: "party-viewers-pill", "{party_viewers()} guests" }
                                        }

                                        div { class: "segmented-control", style: "margin: 10px 0;",
                                            button {
                                                class: if is_qr { "selected" } else { "" },
                                                onclick: {
                                                    let api = api_mode.clone();
                                                    let pid = pid_mode.clone();
                                                    let hs = hsec_mode.clone();
                                                    move |_| {
                                                        party_auth_mode.set("qr".to_string());
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        spawn(async move {
                                                            let _ = api.control_party(&pid, &hs, "auth_mode", None, None, None, None, None, Some("qr")).await;
                                                        });
                                                    }
                                                },
                                                "QR Code Mode"
                                            }
                                            button {
                                                class: if !is_qr { "selected" } else { "" },
                                                onclick: {
                                                    let api = api_mode.clone();
                                                    let pid = pid_mode.clone();
                                                    let hs = hsec_mode.clone();
                                                    move |_| {
                                                        party_auth_mode.set("otp".to_string());
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        spawn(async move {
                                                            let _ = api.control_party(&pid, &hs, "auth_mode", None, None, None, None, None, Some("otp")).await;
                                                        });
                                                    }
                                                },
                                                "6-Digit OTP Mode"
                                            }
                                        }

                                        if is_qr {
                                            div { class: "party-qr-wrap",
                                                div { class: "party-qr-box", dangerous_inner_html: "{party.qr_svg}" }
                                                p { class: "muted", "Guest scans once within 5 min. Only host controls Play/Pause/Seek." }
                                            }
                                        } else {
                                            div { class: "party-otp-display",
                                                span { class: "muted", "Share Party Link + 6-Digit OTP (valid 5 min)" }
                                                div { class: "party-otp-digits", "{party.otp}" }
                                                code { "{party.otp_url}" }
                                            }
                                        }

                                        div { class: "share-section-title", "Share Movie Party via" }
                                        div { class: "party-share-row",
                                            a {
                                                class: "party-social-btn wa",
                                                href: "{wa_href}",
                                                target: "_blank",
                                                rel: "noopener noreferrer",
                                                "WhatsApp"
                                            }
                                            a {
                                                class: "party-social-btn tg",
                                                href: "{tg_href}",
                                                target: "_blank",
                                                rel: "noopener noreferrer",
                                                "Telegram"
                                            }
                                            button {
                                                class: "party-social-btn arattai",
                                                onclick: move |_| {
                                                    let t = arattai_txt.clone();
                                                    let u = arattai_url.clone();
                                                    let mut toast = toast;
                                                    spawn(async move {
                                                        let mut ev = document::eval(&format!(
                                                            r#"(async function() {{
                                                                try {{
                                                                    if (navigator.clipboard) await navigator.clipboard.writeText({t:?});
                                                                    if (navigator.share) {{
                                                                        await navigator.share({{ title: 'FastMojoApp Movie Party', text: {t:?}, url: {u:?} }});
                                                                        dioxus.send('SHARED');
                                                                    }} else {{
                                                                        dioxus.send('COPIED');
                                                                    }}
                                                                }} catch (_) {{
                                                                    dioxus.send('COPIED');
                                                                }}
                                                            }})();"#
                                                        ));
                                                        if let Ok(st) = ev.recv::<String>().await {
                                                            if st == "COPIED" {
                                                                toast.success("Invite copied! Paste in Arattai to send.");
                                                            }
                                                        }
                                                    });
                                                },
                                                "Arattai"
                                            }
                                            button {
                                                class: "party-social-btn",
                                                onclick: move |_| {
                                                    let t = copy_txt.clone();
                                                    spawn(async move {
                                                        let _ = document::eval(&format!("navigator.clipboard && navigator.clipboard.writeText({t:?}).catch(function(){{}});"));
                                                    });
                                                    toast.success("Party invite copied");
                                                },
                                                "Copy Invite"
                                            }
                                        }

                                        div { class: "party-actions-row", style: "margin-top: 12px;",
                                            button {
                                                class: if projector_mode() { "button primary sm" } else { "button secondary sm" },
                                                onclick: {
                                                    let api = api.clone();
                                                    let pid = party.party_id.clone();
                                                    let hs = party.host_secret.clone();
                                                    move |_| {
                                                        let next = !projector_mode();
                                                        projector_mode.set(next);
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        spawn(async move {
                                                            let _ = document::eval(&format!(
                                                                "let v = document.querySelector('.player-video'); if (v) {{ v.muted = {next}; v.style.opacity = {}; }}",
                                                                if next { "'0.06'" } else { "'1'" }
                                                            ));
                                                            let _ = api.control_party(&pid, &hs, "projector", None, None, None, None, Some(next), None).await;
                                                        });
                                                    }
                                                },
                                                if projector_mode() { "Projector Silent: ON" } else { "Projector Mode (Silent Background)" }
                                            }
                                            button {
                                                class: "button danger sm",
                                                onclick: {
                                                    let api = api.clone();
                                                    let pid = party.party_id.clone();
                                                    let hs = party.host_secret.clone();
                                                    move |_| {
                                                        let api = api.clone();
                                                        let pid = pid.clone();
                                                        let hs = hs.clone();
                                                        active_party.set(None);
                                                        projector_mode.set(false);
                                                        drawer.set(None);
                                                        spawn(async move {
                                                            let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = false; v.style.opacity = '1'; }");
                                                            let _ = api.control_party(&pid, &hs, "stop", None, None, None, None, Some(false), None).await;
                                                            let _ = api.set_projector_mode(false).await;
                                                        });
                                                        toast.info("Movie Party stopped; Windows sleep restored.");
                                                    }
                                                },
                                                "Stop Streaming"
                                            }
                                        }
                                    }
                                }
                            } else {
                                div { class: "stack-gap-sm",
                                    p { class: "muted",
                                        "Create a host-controlled Movie Party. Guests join within 5 minutes via QR Code or 6-digit OTP and stay synced with your YouTube-style LIVE bar."
                                    }
                                    label { class: "field-label", "Authentication Mode" }
                                    div { class: "segmented-control",
                                        button {
                                            class: if party_auth_mode() == "qr" { "selected" } else { "" },
                                            onclick: move |_| party_auth_mode.set("qr".to_string()),
                                            "QR Code (5 min)"
                                        }
                                        button {
                                            class: if party_auth_mode() == "otp" { "selected" } else { "" },
                                            onclick: move |_| party_auth_mode.set("otp".to_string()),
                                            "6-Digit OTP (5 min)"
                                        }
                                    }
                                    div { class: "setting-row", style: "margin-top: 8px;",
                                        div {
                                            strong { "Projector Mode (Silent Background)" }
                                            p { class: "muted", "Silence PC audio/video & keep Windows awake while TV/guests watch." }
                                        }
                                        button {
                                            class: if projector_mode() { "button primary sm" } else { "button secondary sm" },
                                            onclick: move |_| projector_mode.set(!projector_mode()),
                                            if projector_mode() { "Enabled" } else { "Off" }
                                        }
                                    }
                                    button {
                                        class: "button primary",
                                        style: "margin-top: 10px; width: 100%; justify-content: center;",
                                        disabled: party_busy(),
                                        onclick: {
                                            let api = api.clone();
                                            let fn_p = filename.clone();
                                            move |_| {
                                                let api = api.clone();
                                                let fn_p = fn_p.clone();
                                                let mode = party_auth_mode();
                                                let proj = projector_mode();
                                                let track = selected_audio_track().unwrap_or(0);
                                                party_busy.set(true);
                                                spawn(async move {
                                                    let mut ev = document::eval("let v = document.querySelector('.player-video'); dioxus.send(v ? [v.currentTime||0, v.paused ? 0 : 1, v.duration||0] : [0,1,0]);");
                                                    let (pos, playing, dur) = match ev.recv::<Vec<f64>>().await {
                                                        Ok(v) if v.len() >= 3 => (v[0], v[1] > 0.5, v[2]),
                                                        _ => (0.0, true, 0.0),
                                                    };
                                                    match api.create_party(&fn_p, &mode, pos, playing, dur, track, proj).await {
                                                        Ok(res) => {
                                                            party_join_rem.set(res.expires_in_sec);
                                                            party_viewers.set(0);
                                                            if proj {
                                                                let _ = document::eval("let v = document.querySelector('.player-video'); if (v) { v.muted = true; v.style.opacity = '0.06'; }");
                                                            }
                                                            active_party.set(Some(res));
                                                        }
                                                        Err(e) => toast.error(e),
                                                    }
                                                    party_busy.set(false);
                                                });
                                            }
                                        },
                                        if party_busy() { "Starting Party…" } else { "Start Movie Party" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Windows 11-Style Share Modal
            if drawer() == Some("share") {
                {
                    let copy_url = url.clone();
                    let copy_link_url = url.clone();
                    let sys_url = url.clone();
                    let sys_name = filename.clone();
                    let mail_name = filename.clone();
                    let mail_url = url.clone();
                    let tab_url = url.clone();
                    let dl_url = url.clone();
                    let dl_name = filename.clone();
                    let is_local_share = is_local;
                    let thumb_url = url.clone();

                    rsx! {
                        div {
                            class: "player-drawer-backdrop",
                            onclick: move |_| drawer.set(None),
                            div {
                                class: "player-drawer-modal photo-share-modal",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "player-drawer-header",
                                    h4 {
                                        Icon { kind: IconKind::Share, size: 17 }
                                        span { "Share" }
                                    }
                                    button {
                                        class: "icon-button sm",
                                        title: "Close Share",
                                        onclick: move |_| drawer.set(None),
                                        Icon { kind: IconKind::Close, size: 16 }
                                    }
                                }

                                div { class: "player-drawer-body photo-share-body",
                                    // Shared File Summary Card
                                    div { class: "share-file-card",
                                        div { class: "share-file-thumb",
                                            img { src: "{thumb_url}", alt: "{filename}" }
                                        }
                                        div { class: "share-file-meta",
                                            div { class: "share-file-name", title: "{filename}", "{filename}" }
                                            div { class: "share-file-sub",
                                                span { "{size_badge_text}" }
                                                span { "•" }
                                                span { "{ext_badge_text}" }
                                                span { "•" }
                                                span { "{photo_dims}" }
                                            }
                                        }
                                        div { class: "share-file-actions",
                                            button {
                                                class: "share-mini-pill",
                                                title: "Open Adjust & Filters",
                                                onclick: move |_| {
                                                    photo_edit_open.set(true);
                                                    drawer.set(None);
                                                },
                                                Icon { kind: IconKind::Edit, size: 13 }
                                                span { "Edit" }
                                            }
                                            button {
                                                class: "share-mini-icon-btn",
                                                title: "Copy image bitmap or link",
                                                onclick: move |_| {
                                                    let u = copy_url.clone();
                                                    let mut fb = share_feedback;
                                                    spawn(async move {
                                                        let mut ev = document::eval(&format!(
                                                            "(async function() {{
                                                                try {{
                                                                    let targetUrl = ({is_local_share} || {u:?}.startsWith('blob:')) ? {u:?} : (window.location.origin + {u:?});
                                                                    let img = document.getElementById('fastmojo-photo-img');
                                                                    if (img && window.ClipboardItem && navigator.clipboard && navigator.clipboard.write) {{
                                                                        let c = document.createElement('canvas');
                                                                        c.width = img.naturalWidth || img.width;
                                                                        c.height = img.naturalHeight || img.height;
                                                                        let ctx = c.getContext('2d');
                                                                        ctx.drawImage(img, 0, 0);
                                                                        let blob = await new Promise(res => c.toBlob(res, 'image/png'));
                                                                        if (blob) {{
                                                                            await navigator.clipboard.write([new ClipboardItem({{ 'image/png': blob }})]);
                                                                            dioxus.send('Image copied to clipboard');
                                                                            return;
                                                                        }}
                                                                    }}
                                                                    await navigator.clipboard.writeText(targetUrl);
                                                                    dioxus.send('Link copied to clipboard');
                                                                }} catch (_) {{
                                                                    try {{
                                                                        await navigator.clipboard.writeText({u:?});
                                                                        dioxus.send('Link copied to clipboard');
                                                                    }} catch (__) {{
                                                                        dioxus.send('Clipboard unavailable');
                                                                    }}
                                                                }}
                                                            }})();"
                                                        ));
                                                        if let Ok(msg) = ev.recv::<String>().await {
                                                            fb.set(Some(msg));
                                                        }
                                                    });
                                                },
                                                Icon { kind: IconKind::Link, size: 15 }
                                            }
                                        }
                                    }

                                    if let Some(msg) = share_feedback.read().as_ref() {
                                        div { class: "share-feedback-pill", "{msg}" }
                                    }

                                    div { class: "share-section-divider" }
                                    div { class: "share-section-title", "Share using" }

                                    div { class: "share-apps-grid",
                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let su = sys_url.clone();
                                                let sn = sys_name.clone();
                                                let mut fb = share_feedback;
                                                spawn(async move {
                                                    let mut ev = document::eval(&format!(
                                                        "(async function() {{
                                                            let fullUrl = ({is_local_share} || {su:?}.startsWith('blob:')) ? {su:?} : (window.location.origin + {su:?});
                                                            if (navigator.share) {{
                                                                try {{
                                                                    await navigator.share({{ title: {sn:?}, text: {sn:?}, url: fullUrl }});
                                                                    dioxus.send('Opened system share dialog');
                                                                    return;
                                                                }} catch (err) {{
                                                                    if (err && err.name === 'AbortError') {{
                                                                        dioxus.send('Share cancelled');
                                                                        return;
                                                                    }}
                                                                }}
                                                            }}
                                                            if (navigator.clipboard) {{
                                                                await navigator.clipboard.writeText(fullUrl);
                                                                dioxus.send('System Share not supported here — copied link instead');
                                                            }} else {{
                                                                dioxus.send('System Share unavailable in this browser');
                                                            }}
                                                        }})();"
                                                    ));
                                                    if let Ok(msg) = ev.recv::<String>().await {
                                                        fb.set(Some(msg));
                                                    }
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-blue",
                                                Icon { kind: IconKind::Share, size: 20 }
                                            }
                                            span { class: "share-app-label", "Nearby Share" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let lu = copy_link_url.clone();
                                                let mut fb = share_feedback;
                                                spawn(async move {
                                                    let mut ev = document::eval(&format!(
                                                        "(async function() {{
                                                            let fullUrl = ({is_local_share} || {lu:?}.startsWith('blob:')) ? {lu:?} : (window.location.origin + {lu:?});
                                                            try {{
                                                                await navigator.clipboard.writeText(fullUrl);
                                                                dioxus.send('Link copied to clipboard');
                                                            }} catch (_) {{
                                                                dioxus.send('Copy failed');
                                                            }}
                                                        }})();"
                                                    ));
                                                    if let Ok(msg) = ev.recv::<String>().await {
                                                        fb.set(Some(msg));
                                                    }
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-slate",
                                                Icon { kind: IconKind::Link, size: 20 }
                                            }
                                            span { class: "share-app-label", "Copy Link" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let mut fb = share_feedback;
                                                spawn(async move {
                                                    let mut ev = document::eval(
                                                        "(async function() {
                                                            try {
                                                                let img = document.getElementById('fastmojo-photo-img');
                                                                if (!img) { dioxus.send('Image not loaded'); return; }
                                                                let c = document.createElement('canvas');
                                                                c.width = img.naturalWidth || img.width;
                                                                c.height = img.naturalHeight || img.height;
                                                                c.getContext('2d').drawImage(img, 0, 0);
                                                                let blob = await new Promise(res => c.toBlob(res, 'image/png'));
                                                                if (blob && window.ClipboardItem && navigator.clipboard && navigator.clipboard.write) {
                                                                    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
                                                                    dioxus.send('Copied image to clipboard');
                                                                } else {
                                                                    dioxus.send('Clipboard image write not supported');
                                                                }
                                                            } catch (_) {
                                                                dioxus.send('Failed to copy image');
                                                            }
                                                        })();"
                                                    );
                                                    if let Ok(msg) = ev.recv::<String>().await {
                                                        fb.set(Some(msg));
                                                    }
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-indigo",
                                                Icon { kind: IconKind::Image, size: 20 }
                                            }
                                            span { class: "share-app-label", "Copy Image" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let mn = mail_name.clone();
                                                let mu = mail_url.clone();
                                                spawn(async move {
                                                    let _ = document::eval(&format!(
                                                        "let fullUrl = ({is_local_share} || {mu:?}.startsWith('blob:')) ? {mu:?} : (window.location.origin + {mu:?});
                                                         window.location.href = 'mailto:?subject=' + encodeURIComponent('Shared: ' + {mn:?}) + '&body=' + encodeURIComponent(fullUrl);"
                                                    ));
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-sky",
                                                Icon { kind: IconKind::File, size: 20 }
                                            }
                                            span { class: "share-app-label", "Email" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                let tu = tab_url.clone();
                                                spawn(async move {
                                                    let _ = document::eval(&format!("window.open({tu:?}, '_blank');"));
                                                });
                                            },
                                            div { class: "share-app-icon share-accent-teal",
                                                Icon { kind: IconKind::ArrowUpRight, size: 20 }
                                            }
                                            span { class: "share-app-label", "New Tab" }
                                        }

                                        a {
                                            class: "share-app-tile",
                                            href: "{dl_url}",
                                            download: "{dl_name}",
                                            div { class: "share-app-icon share-accent-emerald",
                                                Icon { kind: IconKind::Download, size: 20 }
                                            }
                                            span { class: "share-app-label", "Download" }
                                        }

                                        button {
                                            class: "share-app-tile",
                                            onclick: move |_| {
                                                on_close.call(());
                                                nav.push(Route::Convert {});
                                            },
                                            div { class: "share-app-icon share-accent-red",
                                                Icon { kind: IconKind::Convert, size: 20 }
                                            }
                                            span { class: "share-app-label", "File Studio" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Delete Confirmation inside Viewer
            if confirm_delete() {
                {
                    let del_name = filename.clone();
                    let del_name_btn = del_name.clone();
                    let is_local_del = is_local;
                    rsx! {
                        div {
                            class: "player-drawer-backdrop",
                            onclick: move |_| confirm_delete.set(false),
                            div {
                                class: "player-drawer-modal photo-delete-confirm",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "player-drawer-header",
                                    h4 {
                                        Icon { kind: IconKind::Trash, size: 17 }
                                        span { "Delete Image" }
                                    }
                                    button {
                                        class: "icon-button sm",
                                        onclick: move |_| confirm_delete.set(false),
                                        Icon { kind: IconKind::Close, size: 16 }
                                    }
                                }
                                div { class: "player-drawer-body",
                                    p { class: "photo-delete-msg",
                                        if is_local_del {
                                            "Remove "
                                        } else {
                                            "Permanently delete "
                                        }
                                        strong { "{del_name}" }
                                        if is_local_del {
                                            " from your local library?"
                                        } else {
                                            " from server storage?"
                                        }
                                    }
                                    div { class: "photo-delete-actions",
                                        button {
                                            class: "button secondary sm",
                                            onclick: move |_| confirm_delete.set(false),
                                            "Cancel"
                                        }
                                        button {
                                            class: "button danger sm",
                                            onclick: move |_| {
                                                confirm_delete.set(false);
                                                on_delete.call(del_name_btn.clone());
                                            },
                                            "Delete"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Playback Queue & Playlist Reorder Modal
            if drawer() == Some("queue") {
                div {
                    class: "player-drawer-backdrop",
                    onclick: move |_| drawer.set(None),
                    div {
                        class: "player-drawer-modal queue-drawer-modal",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "player-drawer-header",
                            h4 {
                                Icon { kind: IconKind::Playlist, size: 18 }
                                span { "Playback Queue ({queue.read().len()} items)" }
                            }
                            div { style: "display: flex; align-items: center; gap: 8px;",
                                button {
                                    class: "icon-button sm",
                                    onclick: move |_| drawer.set(None),
                                    Icon { kind: IconKind::Close, size: 16 }
                                }
                            }
                        }
                        div { class: "player-drawer-body",
                            div { class: "queue-list",
                                for (idx, track_name) in queue.read().iter().enumerate() {
                                    {
                                        let is_active = track_name == &filename;
                                        let track_copy = track_name.clone();
                                        let track_display = track_name.clone();
                                        let can_move_up = idx > 0;
                                        let can_move_down = idx + 1 < queue.read().len();

                                        rsx! {
                                            div {
                                                key: "{track_name}-{idx}",
                                                class: if is_active { "queue-item is-active" } else { "queue-item" },
                                                draggable: "true",
                                                ondragstart: move |_| dragged_index.set(Some(idx)),
                                                ondragover: move |e| e.prevent_default(),
                                                ondrop: move |_| {
                                                    if let Some(from) = dragged_index() {
                                                        if from != idx {
                                                            let mut list = queue.read().clone();
                                                            let item = list.remove(from);
                                                            list.insert(idx, item);
                                                            queue.set(list);
                                                        }
                                                    }
                                                    dragged_index.set(None);
                                                },
                                                div { class: "queue-grip", title: "Drag to reorder",
                                                    Icon { kind: IconKind::Grip, size: 14 }
                                                }
                                                div { class: "queue-idx", "#{idx + 1}" }
                                                div {
                                                    class: "queue-info",
                                                    onclick: {
                                                        let t = track_copy.clone();
                                                        move |_| on_select.call(t.clone())
                                                    },
                                                    span { class: "queue-title", "{track_display}" }
                                                    if is_active {
                                                        span { class: "queue-badge-playing", "▶ NOW PLAYING" }
                                                    }
                                                }
                                                div { class: "queue-actions",
                                                    if can_move_up {
                                                        button {
                                                            class: "icon-button sm",
                                                            title: "Move Up in Queue",
                                                            onclick: move |_| {
                                                                let mut list = queue.read().clone();
                                                                list.swap(idx, idx - 1);
                                                                queue.set(list);
                                                            },
                                                            Icon { kind: IconKind::ArrowUp, size: 13 }
                                                        }
                                                    }
                                                    if can_move_down {
                                                        button {
                                                            class: "icon-button sm",
                                                            title: "Move Down in Queue",
                                                            onclick: move |_| {
                                                                let mut list = queue.read().clone();
                                                                list.swap(idx, idx + 1);
                                                                queue.set(list);
                                                            },
                                                            Icon { kind: IconKind::ArrowDown, size: 13 }
                                                        }
                                                    }
                                                    button {
                                                        class: "icon-button sm danger",
                                                        title: "Remove from Queue",
                                                        onclick: move |_| {
                                                            let mut list = queue.read().clone();
                                                            if list.len() > 1 {
                                                                list.remove(idx);
                                                                queue.set(list);
                                                            }
                                                        },
                                                        Icon { kind: IconKind::Close, size: 13 }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn EqBandSlider(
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
