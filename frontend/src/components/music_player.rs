use dioxus::prelude::*;

use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;

const DEFAULT_MUSIC_COVER: Asset = asset!("/assets/music_cover_default.svg");

#[derive(Clone, PartialEq, Debug)]
pub struct MusicTrack {
    pub name: String,
    pub artist: String,
    pub url: String,
    pub is_local: bool,
}

#[derive(Clone, Copy)]
pub struct MusicPlayerState {
    pub current: Signal<Option<MusicTrack>>,
    pub queue: Signal<Vec<MusicTrack>>,
    pub expanded: Signal<bool>,
    pub playing: Signal<bool>,
    pub volume: Signal<f64>,
    pub current_time: Signal<f64>,
    pub duration: Signal<f64>,
}

impl MusicPlayerState {
    pub fn play_track(&mut self, track: MusicTrack, queue: Vec<MusicTrack>) {
        let final_queue = if queue.is_empty() {
            vec![track.clone()]
        } else {
            queue
        };
        let vol = *self.volume.peek();
        self.queue.set(final_queue.clone());
        self.current_time.set(0.0);
        self.duration.set(0.0);
        self.playing.set(true);
        self.current.set(Some(track.clone()));
        self.expanded.set(true);
        sync_native_audio_play(&track, &final_queue, vol);
    }

    pub fn close(&mut self) {
        self.playing.set(false);
        self.current.set(None);
        self.expanded.set(false);
        self.current_time.set(0.0);
        self.duration.set(0.0);
        sync_native_audio_stop();
        sync_native_media_state(false, false, "", "", 0.0, 0.0);
    }

    pub fn step_track(&mut self, delta: isize) {
        let q = self.queue.read().clone();
        if q.is_empty() {
            return;
        }
        let cur_url = self.current.read().as_ref().map(|t| t.url.clone());
        let cur_idx = cur_url
            .and_then(|u| q.iter().position(|t| t.url == u))
            .unwrap_or(0);
        let len = q.len() as isize;
        let next_idx = ((cur_idx as isize + delta).rem_euclid(len)) as usize;
        let next_track = q[next_idx].clone();
        let vol = *self.volume.peek();
        self.current_time.set(0.0);
        self.duration.set(0.0);
        self.playing.set(true);
        self.current.set(Some(next_track.clone()));
        sync_native_audio_play(&next_track, &q, vol);
    }
}

pub fn provide_music_player_state() -> MusicPlayerState {
    let state = MusicPlayerState {
        current: use_signal(|| None),
        queue: use_signal(Vec::new),
        expanded: use_signal(|| false),
        playing: use_signal(|| false),
        volume: use_signal(|| 100.0_f64),
        current_time: use_signal(|| 0.0_f64),
        duration: use_signal(|| 0.0_f64),
    };
    use_context_provider(|| state);
    state
}

pub fn use_music_player() -> MusicPlayerState {
    use_context::<MusicPlayerState>()
}

pub fn parse_music_meta(filename: &str, is_local: bool) -> (String, String) {
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename)
        .trim();
    if let Some((left, right)) = stem.split_once(" - ") {
        let artist = left.trim();
        let title = right.trim();
        if !artist.is_empty() && !title.is_empty() {
            return (artist.to_string(), title.to_string());
        }
    }
    let fallback_artist = if is_local {
        "Local Audio".to_string()
    } else {
        "FastMojo Library".to_string()
    };
    (fallback_artist, stem.to_string())
}

fn format_mm_ss(sec: f64) -> String {
    if !sec.is_finite() || sec < 0.0 {
        return "00:00".to_string();
    }
    let total = sec.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn sync_native_audio_play(track: &MusicTrack, queue: &[MusicTrack], volume_pct: f64) {
    let url_j = serde_json::to_string(&track.url).unwrap_or_else(|_| "\"\"".to_string());
    let title_j = serde_json::to_string(&track.name).unwrap_or_else(|_| "\"\"".to_string());
    let artist_j = serde_json::to_string(&track.artist).unwrap_or_else(|_| "\"\"".to_string());
    let queue_items: Vec<serde_json::Value> = queue
        .iter()
        .take(500)
        .map(|t| {
            serde_json::json!({
                "url": t.url,
                "title": t.name,
                "artist": t.artist,
            })
        })
        .collect();
    let queue_j = serde_json::to_string(&queue_items).unwrap_or_else(|_| "[]".to_string());
    let js = format!(
        "(function(){{ \
            if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ \
                const a = document.getElementById('fma-global-audio'); \
                if (a) {{ try {{ a.pause(); a.removeAttribute('src'); a.load(); }} catch (_) {{}} }} \
                try {{ \
                    window.FastMojoNative.postMessage(JSON.stringify({{ \
                        type: 'native_audio', action: 'play', url: {url_j}, title: {title_j}, artist: {artist_j}, volume: {volume_pct}, queue: {queue_j} \
                    }})); \
                }} catch (_) {{}} \
            }} \
        }})();"
    );
    let _ = document::eval(&js);
}

fn sync_native_audio_stop() {
    let _ = document::eval(
        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') { \
            try { window.FastMojoNative.postMessage(JSON.stringify({ type: 'native_audio', action: 'stop' })); } catch (_) {} \
        }",
    );
}

fn sync_native_media_state(
    active: bool,
    playing: bool,
    title: &str,
    artist: &str,
    pos_sec: f64,
    dur_sec: f64,
) {
    let title_j = serde_json::to_string(title).unwrap_or_else(|_| "\"\"".to_string());
    let artist_j = serde_json::to_string(artist).unwrap_or_else(|_| "\"\"".to_string());
    let pos_ms = if pos_sec.is_finite() && pos_sec > 0.0 {
        (pos_sec * 1000.0) as u64
    } else {
        0
    };
    let dur_ms = if dur_sec.is_finite() && dur_sec > 0.0 {
        (dur_sec * 1000.0) as u64
    } else {
        0
    };
    let js = format!(
        "(function(){{ \
            const payload = {{ type: 'media_state', active: {active}, playing: {playing}, title: {title_j}, artist: {artist_j}, positionMs: {pos_ms}, durationMs: {dur_ms} }}; \
            if (window.FastMojoNative) {{ try {{ window.FastMojoNative.postMessage(JSON.stringify(payload)); }} catch (_) {{}} }} \
            if ('mediaSession' in navigator) {{ \
                try {{ \
                    if ({active}) {{ \
                        navigator.mediaSession.metadata = new MediaMetadata({{ title: {title_j}, artist: {artist_j} }}); \
                        navigator.mediaSession.playbackState = {playing} ? 'playing' : 'paused'; \
                    }} else {{ \
                        navigator.mediaSession.playbackState = 'none'; \
                    }} \
                }} catch (_) {{}} \
            }} \
        }})();"
    );
    let _ = document::eval(&js);
}

#[component]
pub fn MusicPlayerOverlay() -> Element {
    let mut state = use_music_player();
    let mut toast = use_toast();
    let mut last_sync_sec = use_signal(|| -10.0_f64);

    // Bridge Android MediaSession + browser mediaSession commands into Dioxus state.
    use_effect(move || {
        spawn(async move {
            let mut ev = document::eval(
                r#"
                if (!window.__fma_music_bridge_bound) {
                    window.__fma_music_bridge_bound = true;
                    window.__fma_music = {
                        ctx: null,
                        gain: null,
                        src: null,
                        el: null,
                        hasNative: function() {
                            return !!(window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function');
                        },
                        postNative: function(payload) {
                            try {
                                window.FastMojoNative.postMessage(JSON.stringify(payload));
                            } catch (_) {}
                        },
                        ensureAudio: function() {
                            const a = document.getElementById('fma-global-audio');
                            if (!a) return null;
                            return a;
                        },
                        setVolume: function(pct) {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'volume', volume: Number(pct) });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (!a) return;
                            const val = Math.max(0, Math.min(200, pct)) / 100.0;
                            if (val > 1.0 && !this.ctx && (window.AudioContext || window.webkitAudioContext)) {
                                try {
                                    const AC = window.AudioContext || window.webkitAudioContext;
                                    this.ctx = new AC();
                                    this.src = this.ctx.createMediaElementSource(a);
                                    this.gain = this.ctx.createGain();
                                    this.src.connect(this.gain);
                                    this.gain.connect(this.ctx.destination);
                                    this.el = a;
                                } catch (_) {}
                            }
                            if (this.gain && this.el === a) {
                                this.gain.gain.value = val;
                                if (this.ctx && this.ctx.state === 'suspended') {
                                    this.ctx.resume().catch(function(){});
                                }
                            } else {
                                a.volume = Math.min(1.0, val);
                            }
                        },
                        toggle: function() {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'toggle' });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (!a) return;
                            if (a.paused) a.play().catch(function(){});
                            else a.pause();
                        },
                        play: function() {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'play' });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (a) a.play().catch(function(){});
                        },
                        pause: function() {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'pause' });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (a) a.pause();
                        },
                        seek: function(sec) {
                            if (this.hasNative()) {
                                this.postNative({ type: 'native_audio', action: 'seek', positionMs: Math.max(0, Math.round(Number(sec || 0) * 1000)) });
                                return;
                            }
                            const a = this.ensureAudio();
                            if (a && isFinite(sec)) a.currentTime = Math.max(0, sec);
                        },
                        pickOutput: async function() {
                            const a = this.ensureAudio();
                            if (a && a.remote && typeof a.remote.prompt === 'function') {
                                try { await a.remote.prompt(); return 'OK'; } catch (_) { return 'CANCEL'; }
                            }
                            return 'NO_REMOTE';
                        }
                    };
                    window.__fma_music_cmd = function(cmd, posSec) {
                        if (cmd === 'play') window.__fma_music.play();
                        else if (cmd === 'pause') window.__fma_music.pause();
                        else if (cmd === 'toggle') window.__fma_music.toggle();
                        else if (cmd === 'seek') window.__fma_music.seek(Number(posSec || 0));
                        else if (cmd === 'next' || cmd === 'prev' || cmd === 'stop') {
                            dioxus.send(cmd);
                        }
                    };
                    window.__fma_music_native_sync = function(raw) {
                        try {
                            const s = typeof raw === 'string' ? raw : JSON.stringify(raw);
                            dioxus.send('sync:' + s);
                        } catch (_) {}
                    };
                    if ('mediaSession' in navigator) {
                        try {
                            navigator.mediaSession.setActionHandler('play', function() { window.__fma_music.play(); });
                            navigator.mediaSession.setActionHandler('pause', function() { window.__fma_music.pause(); });
                            navigator.mediaSession.setActionHandler('previoustrack', function() { dioxus.send('prev'); });
                            navigator.mediaSession.setActionHandler('nexttrack', function() { dioxus.send('next'); });
                            navigator.mediaSession.setActionHandler('seekto', function(d) {
                                if (d && typeof d.seekTime === 'number') window.__fma_music.seek(d.seekTime);
                            });
                        } catch (_) {}
                    }
                }
                "#,
            );
            while let Ok(cmd) = ev.recv::<String>().await {
                if let Some(json_str) = cmd.strip_prefix("sync:") {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str) {
                        let event = v.get("event").and_then(|x| x.as_str()).unwrap_or("");
                        if event == "stop" {
                            state.playing.set(false);
                            state.current.set(None);
                            state.expanded.set(false);
                            state.current_time.set(0.0);
                            state.duration.set(0.0);
                            continue;
                        }
                        if let Some(p) = v.get("playing").and_then(|x| x.as_bool()) {
                            state.playing.set(p);
                        }
                        if let Some(pos_ms) = v.get("positionMs").and_then(|x| x.as_f64()) {
                            state.current_time.set((pos_ms / 1000.0).max(0.0));
                        }
                        if let Some(dur_ms) = v.get("durationMs").and_then(|x| x.as_f64()) {
                            if dur_ms > 0.0 {
                                state.duration.set(dur_ms / 1000.0);
                            }
                        }
                        if let Some(url) = v.get("url").and_then(|x| x.as_str()) {
                            if !url.is_empty() {
                                let cur_url = state.current.peek().as_ref().map(|t| t.url.clone());
                                if cur_url.as_deref() != Some(url) {
                                    let found = state
                                        .queue
                                        .peek()
                                        .iter()
                                        .find(|t| t.url == url)
                                        .cloned()
                                        .unwrap_or_else(|| MusicTrack {
                                            name: v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                            artist: v.get("artist").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                            url: url.to_string(),
                                            is_local: url.contains("/api/media/local-stream/"),
                                        });
                                    state.current.set(Some(found));
                                }
                            }
                        }
                    }
                    continue;
                }
                match cmd.as_str() {
                    "next" => state.step_track(1),
                    "prev" => state.step_track(-1),
                    "stop" => state.close(),
                    _ => {}
                }
            }
        });
    });

    // Keep Android MediaSession + web mediaSession synced whenever track or playback state changes.
    use_effect(move || {
        let track_opt = state.current.read().clone();
        let is_playing = *state.playing.read();
        let dur = *state.duration.read();
        let pos = *state.current_time.peek();
        if let Some(t) = track_opt {
            sync_native_media_state(true, is_playing, &t.name, &t.artist, pos, dur);
            last_sync_sec.set(pos);
        }
    });

    let Some(track) = state.current.read().clone() else {
        return rsx! {};
    };

    let is_expanded = *state.expanded.read();
    let is_playing = *state.playing.read();
    let cur = *state.current_time.read();
    let dur = *state.duration.read();
    let vol = *state.volume.read();
    let pct = if dur > 0.0 && cur.is_finite() {
        (cur / dur * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let track_name_time = track.name.clone();
    let track_artist_time = track.artist.clone();

    let track_url_art = track.url.clone();
    let mut cover_url = use_signal(|| Option::<String>::None);
    use_effect(use_reactive((&track_url_art,), move |(u,)| {
        let _ = document::eval("if(!window.__fma_ac_err){window.__fma_ac_err=1;document.addEventListener('error',function(e){if(e.target&&e.target.classList&&e.target.classList.contains('lf-audio-cover'))e.target.style.display='none';},true);}");
        let should_play = *state.playing.peek();
        if should_play {
            let _ = document::eval("if(!(window.FastMojoNative&&typeof window.FastMojoNative.postMessage==='function')){setTimeout(function(){var a=document.getElementById('fma-global-audio');if(a){a.play().catch(function(){});}},60);}");
        }
        if u.contains("/api/media/local-stream/a_") {
            cover_url.set(Some(u.replace("/api/media/local-stream/", "/api/media/local-thumb/")));
            return;
        }
        cover_url.set(None);
        spawn(async move {
            let js = format!(
                "(async function(){{ \
                    try {{ \
                        const isNative = !!(window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function'); \
                        const a = document.getElementById('fma-global-audio'); \
                        const targetUrl = {u_json}; \
                        if (a && !isNative) {{ \
                            if (a.getAttribute('src') !== targetUrl) a.setAttribute('src', targetUrl); \
                            try {{ a.load(); }} catch (_) {{}} \
                            try {{ const p = a.play(); if (p && p.catch) p.catch(()=>{{}}); }} catch (_) {{}} \
                        }} else if (a && isNative) {{ \
                            try {{ a.pause(); a.removeAttribute('src'); a.load(); }} catch (_) {{}} \
                        }} \
                        const r = await fetch(targetUrl, {{ headers: {{ Range: 'bytes=0-1572863' }} }}); \
                        if (!r.ok) {{ dioxus.send(''); return; }} \
                        const buf = new Uint8Array(await r.arrayBuffer()); \
                        let imgBlob = null; \
                        for (let i = 0; i + 10 < buf.length; i++) {{ \
                            if (buf[i]===0xFF && buf[i+1]===0xD8 && buf[i+2]===0xFF) {{ \
                                for (let j = i + 4; j + 1 < buf.length; j++) {{ \
                                    if (buf[j]===0xFF && buf[j+1]===0xD9) {{ imgBlob = new Blob([buf.subarray(i, j+2)], {{type:'image/jpeg'}}); break; }} \
                                }} \
                                if (imgBlob) break; \
                            }} \
                            if (buf[i]===0x89 && buf[i+1]===0x50 && buf[i+2]===0x4E && buf[i+3]===0x47) {{ \
                                for (let j = i + 8; j + 7 < buf.length; j++) {{ \
                                    if (buf[j]===0x49 && buf[j+1]===0x45 && buf[j+2]===0x4E && buf[j+3]===0x44) {{ imgBlob = new Blob([buf.subarray(i, j+8)], {{type:'image/png'}}); break; }} \
                                }} \
                                if (imgBlob) break; \
                            }} \
                        }} \
                        if (imgBlob) {{ \
                            if (window.__fma_last_cover) URL.revokeObjectURL(window.__fma_last_cover); \
                            window.__fma_last_cover = URL.createObjectURL(imgBlob); \
                            dioxus.send(window.__fma_last_cover); \
                        }} else {{ dioxus.send(''); }} \
                    }} catch (_) {{ dioxus.send(''); }} \
                }})();",
                u_json = serde_json::to_string(&u).unwrap_or_else(|_| "\"\"".to_string())
            );
            let mut ev = document::eval(&js);
            if let Ok(found) = ev.recv::<String>().await {
                if !found.is_empty() {
                    cover_url.set(Some(found));
                }
            }
        });
    }));

    rsx! {
        // Persistent audio element stays mounted across route changes & minimize/expand transitions.
        audio {
            id: "fma-global-audio",
            key: "{track.url}",
            src: "{track.url}",
            autoplay: true,
            preload: "auto",
            style: "display: none;",
            onplay: move |_| {
                let _ = document::eval("if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') { var a = document.getElementById('fma-global-audio'); if (a) { a.pause(); a.removeAttribute('src'); a.load(); } }");
                state.playing.set(true);
            },
            onpause: move |_| {
                let mut state = state;
                spawn(async move {
                    let mut ev = document::eval("dioxus.send(!(window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function'));");
                    if let Ok(true) = ev.recv::<bool>().await {
                        state.playing.set(false);
                    }
                });
            },
            onloadedmetadata: move |_| {
                let mut state = state;
                spawn(async move {
                    let mut ev = document::eval(
                        "const a = document.getElementById('fma-global-audio'); dioxus.send(a && isFinite(a.duration) ? a.duration : 0);"
                    );
                    if let Ok(d) = ev.recv::<f64>().await {
                        if d > 0.0 {
                            state.duration.set(d);
                        }
                    }
                    let v = *state.volume.peek();
                    let _ = document::eval(&format!("if (window.__fma_music) window.__fma_music.setVolume({v});"));
                });
            },
            ontimeupdate: move |_| {
                let mut state = state;
                let t_name = track_name_time.clone();
                let t_artist = track_artist_time.clone();
                spawn(async move {
                    let mut ev = document::eval(
                        "const a = document.getElementById('fma-global-audio'); dioxus.send(a ? [a.currentTime || 0, isFinite(a.duration) ? a.duration : 0] : [0, 0]);"
                    );
                    if let Ok(vals) = ev.recv::<Vec<f64>>().await {
                        if vals.len() == 2 {
                            let c = vals[0];
                            let d = vals[1];
                            state.current_time.set(c);
                            if d > 0.0 {
                                state.duration.set(d);
                            }
                            if (c - *last_sync_sec.peek()).abs() >= 3.0 {
                                last_sync_sec.set(c);
                                sync_native_media_state(true, *state.playing.peek(), &t_name, &t_artist, c, d);
                            }
                        }
                    }
                });
            },
            onended: move |_| {
                let q_len = state.queue.read().len();
                if q_len > 1 {
                    state.step_track(1);
                } else {
                    state.playing.set(false);
                }
            },
            onerror: move |_| {
                spawn(async move {
                    let mut ev = document::eval(
                        "const a = document.getElementById('fma-global-audio'); \
                         if (!a || !a.error || a.error.code === 1 || !a.getAttribute('src')) { dioxus.send('IGNORE'); } \
                         else { dioxus.send('ERR'); }"
                    );
                    if let Ok(kind) = ev.recv::<String>().await {
                        if kind == "ERR" {
                            state.playing.set(false);
                            toast.error("Unable to play audio track");
                        }
                    }
                });
            },
        }

        if is_expanded {
            // Expanded Frosted-Glass Music Card (reference Image 1)
            div {
                class: "music-card-backdrop",
                role: "dialog",
                aria_modal: "true",
                aria_label: "Music player",
                onclick: move |_| state.expanded.set(false),
                div {
                    class: "music-card-shell",
                    onclick: move |e| e.stop_propagation(),
                    div {
                        class: if cover_url.read().is_some() { "music-card-art" } else { "music-card-art is-fallback" },
                        {
                            let has_cover = cover_url.read().is_some();
                            let cover_src = cover_url.read().clone();
                            rsx! {
                                if let Some(c) = cover_src {
                                    img {
                                        class: "music-card-art-bg",
                                        src: "{c}",
                                        alt: "Cover art",
                                        onerror: move |_| cover_url.set(None),
                                    }
                                } else {
                                    div {
                                        class: if is_playing { "music-card-art-fallback is-playing" } else { "music-card-art-fallback is-paused" },
                                        img {
                                            class: "music-card-art-bg",
                                            src: DEFAULT_MUSIC_COVER,
                                            alt: "Music",
                                            style: "width: 100%; height: 100%; object-fit: cover;",
                                        }
                                        div { class: "fma-vinyl-spin-ring", aria_hidden: "true" }
                                        div { class: "fma-floating-notes", aria_hidden: "true",
                                            span { class: "fma-note n1", "♪" }
                                            span { class: "fma-note n2", "♫" }
                                            span { class: "fma-note n3", "♪" }
                                            span { class: "fma-note n4", "♩" }
                                        }
                                    }
                                }
                                div {
                                    class: if has_cover { "music-card-art-fade" } else { "music-card-art-fade is-fallback" },
                                }
                            }
                        }
                        button {
                            class: "music-card-min-btn",
                            r#type: "button",
                            aria_label: "Minimize to mini player",
                            title: "Minimize",
                            onclick: move |_| state.expanded.set(false),
                            Icon { kind: IconKind::ChevronDown, size: 18 }
                        }
                    }
                    div { class: "music-card-body",
                        div { class: "music-card-meta",
                            div { class: "music-card-title", title: "{track.name}", "{track.name}" }
                            div { class: "music-card-artist", "{track.artist}" }
                        }

                        div { class: "music-card-progress-wrap",
                            input {
                                class: "music-card-seek",
                                r#type: "range",
                                aria_label: "Seek track",
                                min: "0",
                                max: if dur > 0.0 { format!("{dur:.1}") } else { "100".to_string() },
                                step: "0.5",
                                value: "{cur:.1}",
                                style: "--music-pct: {pct:.2}%;",
                                oninput: move |e| {
                                    if let Ok(sec) = e.value().parse::<f64>() {
                                        state.current_time.set(sec);
                                        let _ = document::eval(&format!(
                                            "if (window.__fma_music) window.__fma_music.seek({sec});"
                                        ));
                                    }
                                },
                            }
                            div { class: "music-card-times",
                                span { "{format_mm_ss(cur)}" }
                                span { "{format_mm_ss(dur)}" }
                            }
                        }

                        div { class: "music-card-transport",
                            button {
                                class: "music-ctrl-btn sm",
                                r#type: "button",
                                aria_label: "Close music player",
                                title: "Stop & Close",
                                onclick: move |_| state.close(),
                                Icon { kind: IconKind::Close, size: 20 }
                            }
                            button {
                                class: "music-ctrl-btn",
                                r#type: "button",
                                aria_label: "Previous track",
                                onclick: move |_| state.step_track(-1),
                                Icon { kind: IconKind::SkipBack, size: 22 }
                            }
                            button {
                                class: "music-ctrl-play",
                                r#type: "button",
                                aria_label: if is_playing { "Pause" } else { "Play" },
                                onclick: move |_| {
                                    let _ = document::eval("if (window.__fma_music) window.__fma_music.toggle();");
                                },
                                Icon {
                                    kind: if is_playing { IconKind::Pause } else { IconKind::Play },
                                    size: 24,
                                }
                            }
                            button {
                                class: "music-ctrl-btn",
                                r#type: "button",
                                aria_label: "Next track",
                                onclick: move |_| state.step_track(1),
                                Icon { kind: IconKind::SkipForward, size: 22 }
                            }
                            div { style: "width: 36px;", aria_hidden: "true" }
                        }

                        div { class: "music-card-vol-row",
                            button {
                                class: "music-vol-icon",
                                r#type: "button",
                                aria_label: "Mute or unmute",
                                onclick: move |_| {
                                    let next_v = if *state.volume.peek() > 0.0 { 0.0 } else { 100.0 };
                                    state.volume.set(next_v);
                                    let _ = document::eval(&format!(
                                        "if (window.__fma_music) window.__fma_music.setVolume({next_v});"
                                    ));
                                },
                                Icon {
                                    kind: if vol <= 0.0 { IconKind::VolumeMute } else { IconKind::Volume },
                                    size: 16,
                                }
                            }
                            input {
                                class: "music-card-vol",
                                r#type: "range",
                                aria_label: "Volume",
                                min: "0",
                                max: "200",
                                step: "5",
                                value: "{vol:.0}",
                                style: format!("--vol-pct: {:.1}%;", (vol / 200.0 * 100.0).clamp(0.0, 100.0)),
                                oninput: move |e| {
                                    if let Ok(v) = e.value().parse::<f64>() {
                                        state.volume.set(v);
                                        let _ = document::eval(&format!(
                                            "if (window.__fma_music) window.__fma_music.setVolume({v});"
                                        ));
                                    }
                                },
                            }
                            span { class: "music-vol-label", "{vol:.0}%" }
                        }

                        button {
                            class: "music-output-pill",
                            r#type: "button",
                            onclick: move |_| {
                                let mut toast = toast;
                                spawn(async move {
                                    let mut ev = document::eval(
                                        "(async function(){ return window.__fma_music ? await window.__fma_music.pickOutput() : 'NO_REMOTE'; })().then(r => dioxus.send(r));"
                                    );
                                    if let Ok(res) = ev.recv::<String>().await {
                                        if res == "NO_REMOTE" {
                                            toast.info("Switch speakers via Android Media Output or Bluetooth settings.");
                                        }
                                    }
                                });
                            },
                            Icon { kind: IconKind::Cast, size: 15 }
                            span { "Media output" }
                        }
                    }
                }
            }
        } else {
            // Minimized Dynamic Island Pill (reference Image 2 inspired, stays visible across tabs)
            div {
                class: "music-island-pill",
                role: "region",
                aria_label: "Now playing",
                onclick: move |_| state.expanded.set(true),
                img {
                    class: "music-island-thumb",
                    src: if let Some(ref c) = *cover_url.read() { c.clone() } else { DEFAULT_MUSIC_COVER.to_string() },
                    alt: "",
                    onerror: move |_| cover_url.set(None),
                }
                div { class: "music-island-meta",
                    div { class: "music-island-title", "{track.name}" }
                    div { class: "music-island-artist", "{track.artist}" }
                }
                div {
                    class: "music-island-actions",
                    onclick: move |e| e.stop_propagation(),
                    button {
                        class: "music-island-btn play",
                        r#type: "button",
                        aria_label: if is_playing { "Pause" } else { "Play" },
                        onclick: move |_| {
                            let _ = document::eval("if (window.__fma_music) window.__fma_music.toggle();");
                        },
                        Icon {
                            kind: if is_playing { IconKind::Pause } else { IconKind::Play },
                            size: 16,
                        }
                    }
                    button {
                        class: "music-island-btn",
                        r#type: "button",
                        aria_label: "Next track",
                        onclick: move |_| state.step_track(1),
                        Icon { kind: IconKind::SkipForward, size: 15 }
                    }
                    button {
                        class: "music-island-btn",
                        r#type: "button",
                        aria_label: "Stop and close",
                        onclick: move |_| state.close(),
                        Icon { kind: IconKind::Close, size: 14 }
                    }
                }
                div { class: "music-island-progress",
                    div {
                        class: "music-island-progress-fill",
                        style: "width: {pct:.2}%;",
                    }
                }
            }
        }
    }
}
