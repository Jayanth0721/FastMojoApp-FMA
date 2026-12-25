use dioxus::prelude::*;

use crate::api::types::{PartyPublicInfo, PartySyncState, WatchStreamInfo};
use crate::api::use_api_client;
use crate::app::Route;
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::pages::LostAtSeaView;

fn decode_uri_lossy(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_param_from_location(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let search = web_sys::window()?.location().search().ok()?;
        let trimmed = search.strip_prefix('?').unwrap_or(&search);
        for pair in trimmed.split('&') {
            let mut parts = pair.splitn(2, '=');
            let k = parts.next().unwrap_or("");
            if k == key {
                return Some(decode_uri_lossy(parts.next().unwrap_or("")));
            }
        }
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        None
    }
}

#[component]
pub fn WatchStream(filename: String) -> Element {
    let decoded_name = decode_uri_lossy(&filename);
    let api = use_api_client();
    let nav = use_navigator();
    let mut toast = use_toast();

    let mut info = use_signal(|| None::<WatchStreamInfo>);
    let mut err_msg = use_signal(|| None::<String>);
    let mut reload_nonce = use_signal(|| 0_u32);
    let mut wake_active = use_signal(|| false);

    {
        let api = api.clone();
        let target_name = decoded_name.clone();
        use_effect(move || {
            let _ = reload_nonce();
            let api = api.clone();
            let target_name = target_name.clone();
            err_msg.set(None);
            spawn(async move {
                match api.get_watch_stream(&target_name).await {
                    Ok(meta) => info.set(Some(meta)),
                    Err(e) => {
                        info.set(None);
                        err_msg.set(Some(e));
                    }
                }
            });
        });
    }

    {
        let title_js = decoded_name.clone();
        use_effect(move || {
            let title_js = title_js.clone();
            spawn(async move {
                let mut ev = document::eval(&format!(
                    r#"(async function() {{
                        try {{
                            if ('mediaSession' in navigator) {{
                                navigator.mediaSession.metadata = new MediaMetadata({{
                                    title: {title_js:?},
                                    artist: 'FastMojoApp Wireless Cast'
                                }});
                            }}
                            if ('wakeLock' in navigator) {{
                                window.__fastmojo_wakelock = await navigator.wakeLock.request('screen');
                                dioxus.send('LOCKED');
                            }} else {{
                                dioxus.send('UNSUPPORTED');
                            }}
                        }} catch (_) {{
                            dioxus.send('UNSUPPORTED');
                        }}
                    }})();"#
                ));
                if let Ok(state) = ev.recv::<String>().await {
                    wake_active.set(state == "LOCKED");
                }
            });
        });
    }

    if let Some(err) = err_msg.read().clone() {
        return rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                path_hint: format!("/watch/{decoded_name}"),
                subtitle: format!("This wireless stream is unavailable right now ({err})."),
                cta_label: "Retry Stream".to_string(),
                on_cta: move |_| {
                    let cur = reload_nonce();
                    reload_nonce.set(cur + 1);
                },
                secondary_label: Some("Media Library".to_string()),
                on_secondary: move |_| {
                    nav.push(Route::Media {});
                },
            }
        };
    }

    rsx! {
        div { class: "stream-solo-shell",
            div { class: "stream-solo-topbar",
                div { class: "stream-solo-title-wrap",
                    button {
                        class: "stream-back-btn",
                        r#type: "button",
                        title: "Back to Media Library",
                        aria_label: "Back to Media Library",
                        onclick: move |_| {
                            nav.push(Route::Media {});
                        },
                        Icon { kind: IconKind::ChevronLeft, size: 18 }
                        span { "Back" }
                    }
                    span { class: "stream-mode-chip", "Wireless Cast" }
                    h2 { class: "stream-solo-title", "{decoded_name}" }
                }
                div { class: "stream-solo-actions",
                    if wake_active() {
                        span { class: "stream-wake-pill", "Screen Awake" }
                    }
                    button {
                        class: "button secondary sm",
                        onclick: move |_| {
                            let mut toast = toast;
                            spawn(async move {
                                let mut ev = document::eval(
                                    r#"(async function() {
                                        try {
                                            const v = document.getElementById('watch-solo-video');
                                            if (v && v.remote && typeof v.remote.prompt === 'function') {
                                                await v.remote.prompt();
                                                dioxus.send('OK');
                                            } else {
                                                dioxus.send('NO_REMOTE');
                                            }
                                        } catch (err) {
                                            dioxus.send('ERR:' + (err && err.message ? err.message : 'unavailable'));
                                        }
                                    })();"#,
                                );
                                if let Ok(res) = ev.recv::<String>().await {
                                    if res == "NO_REMOTE" {
                                        toast.info("Use your browser's Cast menu or keep playing right here on TV/Mobile.");
                                    } else if res.starts_with("ERR:") {
                                        toast.info("Wireless Remote Cast was dismissed or unsupported on this device.");
                                    }
                                }
                            });
                        },
                        Icon { kind: IconKind::ArrowUpRight, size: 15 }
                        span { "Cast to TV" }
                    }
                    button {
                        class: "button primary sm",
                        onclick: move |_| {
                            spawn(async move {
                                let _ = document::eval(
                                    "let v = document.getElementById('watch-solo-video'); if (v && v.requestFullscreen) v.requestFullscreen().catch(()=>{});",
                                );
                            });
                        },
                        Icon { kind: IconKind::Maximize, size: 15 }
                        span { "Fullscreen" }
                    }
                }
            }

            if let Some(meta) = info.read().clone() {
                div { class: "stream-solo-stage",
                    video {
                        id: "watch-solo-video",
                        key: "{meta.stream_url}",
                        src: "{meta.stream_url}",
                        controls: true,
                        autoplay: true,
                        playsinline: true,
                        class: "stream-solo-video",
                        onerror: move |_| {
                            err_msg.set(Some("Media stream disconnected or unsupported format".to_string()));
                        },
                    }
                }
            } else {
                div { class: "stream-solo-loading",
                    p { "Connecting to FastMojoApp wireless stream…" }
                }
            }
        }
    }
}

#[component]
pub fn MoviePartyView(party_id: String) -> Element {
    let clean_pid = decode_uri_lossy(&party_id).trim().to_uppercase();
    let api = use_api_client();
    let nav = use_navigator();
    let mut toast = use_toast();

    let mut public_info = use_signal(|| None::<PartyPublicInfo>);
    let mut join_otp = use_signal(String::new);
    let mut joining = use_signal(|| false);
    let mut join_err = use_signal(|| None::<String>);
    let mut fatal_error = use_signal(|| None::<String>);
    let mut reload_nonce = use_signal(|| 0_u32);

    let mut authorized = use_signal(|| false);
    let mut stream_url = use_signal(String::new);
    let mut filename = use_signal(String::new);
    let mut sync_state = use_signal(|| None::<PartySyncState>);
    let mut local_volume = use_signal(|| 100_i32);
    let mut local_muted = use_signal(|| false);
    let mut local_paused = use_signal(|| false);
    let mut wake_active = use_signal(|| false);

    // Fetch public party metadata & auto-redeem `?tk=` QR token when present
    {
        let api = api.clone();
        let pid = clean_pid.clone();
        use_effect(move || {
            let _ = reload_nonce();
            let api = api.clone();
            let pid = pid.clone();
            fatal_error.set(None);
            join_err.set(None);
            spawn(async move {
                match api.get_party_info(&pid).await {
                    Ok(meta) => {
                        if meta.stopped {
                            fatal_error.set(Some("Host stopped this Movie Party.".to_string()));
                            return;
                        }
                        filename.set(meta.filename.clone());
                        if meta.authorized {
                            stream_url.set(meta.stream_url.clone());
                            sync_state.set(meta.sync.clone());
                            authorized.set(true);
                            public_info.set(Some(meta));
                            return;
                        }
                        if !meta.join_open {
                            fatal_error.set(Some(
                                "This 5-minute Movie Party QR/OTP join window has expired."
                                    .to_string(),
                            ));
                            return;
                        }
                        if let Some(tk) = query_param_from_location("tk") {
                            if !tk.is_empty() {
                                joining.set(true);
                                match api.join_party(&pid, "", &tk).await {
                                    Ok(joined) => {
                                        stream_url.set(joined.stream_url);
                                        sync_state.set(Some(joined.sync));
                                        authorized.set(true);
                                    }
                                    Err(err) => {
                                        if err.contains("410") {
                                            fatal_error.set(Some(
                                                "This 5-minute Movie Party QR/OTP join window has expired.".to_string(),
                                            ));
                                        } else {
                                            join_err.set(Some("QR ticket invalid or expired — enter the 6-digit OTP below.".to_string()));
                                        }
                                    }
                                }
                                joining.set(false);
                            }
                        }
                        public_info.set(Some(meta));
                    }
                    Err(err) => {
                        fatal_error.set(Some(format!(
                            "Movie Party \"{pid}\" could not be reached ({err})."
                        )));
                    }
                }
            });
        });
    }

    // Countdown tick while waiting to join
    use_effect(move || {
        if authorized() || fatal_error.read().is_some() {
            return;
        }
        spawn(async move {
            loop {
                let _ = document::eval("new Promise(r => setTimeout(r, 1000))").await;
                if authorized() || fatal_error.read().is_some() {
                    break;
                }
                let mut expired = false;
                if let Some(ref mut meta) = *public_info.write() {
                    if meta.expires_in_sec > 0 {
                        meta.expires_in_sec -= 1;
                    }
                    if meta.expires_in_sec <= 0 {
                        meta.join_open = false;
                        expired = true;
                    }
                }
                if expired {
                    fatal_error.set(Some(
                        "The 5-minute Movie Party join window expired.".to_string(),
                    ));
                    break;
                }
            }
        });
    });

    // Bind guest SSE EventSource + YouTube LIVE / Behind clock + WakeLock + MediaSession call recovery
    {
        let api = api.clone();
        let pid = clean_pid.clone();
        use_effect(move || {
            if !authorized() || fatal_error.read().is_some() {
                return;
            }
            let Some(initial_sync) = sync_state.read().clone() else {
                return;
            };
            let events_url = api.party_events_url(&pid, None);
            let title_str = filename.read().clone();
            let initial_json = serde_json::to_string(&initial_sync).unwrap_or_else(|_| "{}".into());

            spawn(async move {
                let script = format!(
                    r#"(function() {{
                        if (window.__fastmojo_party_cleanup) {{
                            try {{ window.__fastmojo_party_cleanup(); }} catch (_) {{}}
                        }}
                        const eventsUrl = {events_url:?};
                        const initSync = {initial_json};
                        const titleText = {title_str:?};
                        const state = {{
                            pos: Number(initSync.position_sec || 0),
                            playing: Boolean(initSync.is_playing),
                            rate: Number(initSync.playback_rate || 1),
                            updatedMs: Date.now(),
                            stopped: Boolean(initSync.stopped),
                            duration: Number(initSync.duration_sec || 0),
                            guestPaused: false,
                            followingLive: true,
                        }};

                        function expectedHostPos() {{
                            if (!state.playing) return state.pos;
                            const elapsed = Math.max(0, (Date.now() - state.updatedMs) / 1000.0);
                            let target = state.pos + elapsed * Math.max(0.25, state.rate);
                            if (state.duration > 0) target = Math.min(target, state.duration);
                            return target;
                        }}

                        function fmtTime(sec) {{
                            const s = Math.max(0, Math.floor(sec));
                            const h = Math.floor(s / 3600);
                            const m = Math.floor((s % 3600) / 60);
                            const r = s % 60;
                            if (h > 0) return h + ':' + String(m).padStart(2, '0') + ':' + String(r).padStart(2, '0');
                            return String(m).padStart(2, '0') + ':' + String(r).padStart(2, '0');
                        }}

                        function applySync(data, forceSnap) {{
                            if (!data) return;
                            state.pos = Number(data.position_sec || 0);
                            state.playing = Boolean(data.is_playing);
                            state.rate = Number(data.playback_rate || 1);
                            state.updatedMs = Date.now();
                            if (data.duration_sec > 0) state.duration = Number(data.duration_sec);
                            if (data.stopped) {{
                                state.stopped = true;
                                try {{ dioxus.send('STOPPED'); }} catch (_) {{}}
                                return;
                            }}
                            const v = document.getElementById('party-guest-video');
                            if (!v) return;
                            v.playbackRate = state.rate;
                            const target = expectedHostPos();
                            if ((forceSnap || state.followingLive) && !state.guestPaused) {{
                                if (Math.abs(v.currentTime - target) > 1.8) {{
                                    try {{ v.currentTime = target; }} catch (_) {{}}
                                }}
                                if (state.playing && v.paused) {{
                                    v.play().catch(function(){{}});
                                }} else if (!state.playing && !v.paused) {{
                                    v.pause();
                                }}
                            }}
                        }}

                        window.__fastmojo_party_snap_live = function() {{
                            state.guestPaused = false;
                            state.followingLive = true;
                            const v = document.getElementById('party-guest-video');
                            if (v) {{
                                const target = expectedHostPos();
                                try {{ v.currentTime = target; }} catch (_) {{}}
                                if (state.playing) v.play().catch(function(){{}});
                                else v.pause();
                            }}
                            try {{ dioxus.send('RESUMED_LIVE'); }} catch (_) {{}}
                        }};

                        window.__fastmojo_party_toggle_local_pause = function(wantPause) {{
                            state.guestPaused = Boolean(wantPause);
                            state.followingLive = !state.guestPaused;
                            const v = document.getElementById('party-guest-video');
                            if (v) {{
                                if (state.guestPaused) v.pause();
                                else window.__fastmojo_party_snap_live();
                            }}
                        }};

                        if ('mediaSession' in navigator) {{
                            try {{
                                navigator.mediaSession.metadata = new MediaMetadata({{
                                    title: titleText,
                                    artist: 'FastMojoApp Movie Party'
                                }});
                                navigator.mediaSession.setActionHandler('play', function() {{
                                    window.__fastmojo_party_snap_live();
                                }});
                                navigator.mediaSession.setActionHandler('pause', function() {{
                                    window.__fastmojo_party_toggle_local_pause(true);
                                }});
                            }} catch (_) {{}}
                        }}

                        (async function() {{
                            try {{
                                if ('wakeLock' in navigator) {{
                                    window.__fastmojo_party_wakelock = await navigator.wakeLock.request('screen');
                                    dioxus.send('WAKELOCK_OK');
                                }}
                            }} catch (_) {{}}
                        }})();

                        const onVis = function() {{
                            if (document.visibilityState === 'visible') {{
                                if ('wakeLock' in navigator && !window.__fastmojo_party_wakelock) {{
                                    navigator.wakeLock.request('screen').then(function(wl){{ window.__fastmojo_party_wakelock = wl; }}).catch(function(){{}});
                                }}
                                const v = document.getElementById('party-guest-video');
                                if (v && !state.guestPaused && state.playing && v.paused) {{
                                    v.play().catch(function(){{}});
                                }}
                            }}
                        }};
                        document.addEventListener('visibilitychange', onVis);

                        const es = new EventSource(eventsUrl);
                        es.addEventListener('connected', function(ev) {{
                            try {{
                                const parsed = JSON.parse(ev.data);
                                if (parsed && parsed.data) applySync(parsed.data, true);
                            }} catch (_) {{}}
                        }});
                        es.addEventListener('update', function(ev) {{
                            try {{
                                const parsed = JSON.parse(ev.data);
                                if (parsed && parsed.data) applySync(parsed.data, false);
                            }} catch (_) {{}}
                        }});

                        const iv = setInterval(function() {{
                            const v = document.getElementById('party-guest-video');
                            const pill = document.getElementById('party-live-pill');
                            const dot = document.getElementById('party-live-dot');
                            const label = document.getElementById('party-live-label');
                            const timeEl = document.getElementById('party-time-readout');
                            if (!v) return;

                            const hostPos = expectedHostPos();
                            const cur = isFinite(v.currentTime) ? v.currentTime : 0;
                            const dur = (isFinite(v.duration) && v.duration > 0) ? v.duration : state.duration;
                            const diff = hostPos - cur;

                            if (timeEl) {{
                                timeEl.textContent = fmtTime(cur) + ' / ' + (dur > 0 ? fmtTime(dur) : '--:--') + '  (Host ' + fmtTime(hostPos) + ')';
                            }}

                            // Detect external OS interruption (phone call / lock) pausing guest video unexpectedly
                            if (!state.guestPaused && state.playing && v.paused && v.readyState >= 2 && diff > 1.0) {{
                                state.guestPaused = true;
                                state.followingLive = false;
                                try {{ dioxus.send('GUEST_PAUSED'); }} catch (_) {{}}
                            }}

                            const isBehind = state.guestPaused || diff > 2.5 || Math.abs(diff) > 3.5;
                            if (pill && label) {{
                                if (isBehind) {{
                                    pill.classList.remove('is-live');
                                    pill.classList.add('is-behind');
                                    const lag = Math.max(0, Math.round(diff));
                                    label.textContent = lag >= 2 ? ('-' + fmtTime(lag) + '  •  Click LIVE to catch up') : 'Paused  •  Click LIVE to sync';
                                }} else {{
                                    pill.classList.add('is-live');
                                    pill.classList.remove('is-behind');
                                    label.textContent = state.playing ? 'LIVE' : 'LIVE (Host Paused)';
                                }}
                                if (dot) {{
                                    dot.className = isBehind ? 'live-dot-grey' : 'live-dot-red';
                                }}
                            }}
                        }}, 350);

                        applySync(initSync, true);

                        window.__fastmojo_party_cleanup = function() {{
                            clearInterval(iv);
                            es.close();
                            document.removeEventListener('visibilitychange', onVis);
                        }};
                    }})();"#
                );
                let mut ev = document::eval(&script);
                while let Ok(msg) = ev.recv::<String>().await {
                    if msg == "STOPPED" {
                        fatal_error.set(Some("The host ended this Movie Party.".to_string()));
                        break;
                    } else if msg == "WAKELOCK_OK" {
                        wake_active.set(true);
                    } else if msg == "GUEST_PAUSED" {
                        local_paused.set(true);
                    } else if msg == "RESUMED_LIVE" {
                        local_paused.set(false);
                    }
                }
            });
        });
    }

    if let Some(err) = fatal_error.read().clone() {
        return rsx! {
            LostAtSeaView {
                is_fullscreen: true,
                digits: "404".to_string(),
                heading_tag: "Lost at Sea".to_string(),
                path_hint: format!("/party/{clean_pid}"),
                subtitle: err,
                cta_label: "Retry / Rejoin".to_string(),
                on_cta: move |_| {
                    let cur = reload_nonce();
                    reload_nonce.set(cur + 1);
                },
                secondary_label: Some("Home".to_string()),
                on_secondary: move |_| {
                    nav.push(Route::Home {});
                },
            }
        };
    }

    if !authorized() {
        let info_snap = public_info.read().clone();
        let rem_sec = info_snap.as_ref().map(|m| m.expires_in_sec).unwrap_or(300);
        let mins = rem_sec / 60;
        let secs = rem_sec % 60;
        let movie_title = info_snap
            .as_ref()
            .map(|m| m.filename.clone())
            .unwrap_or_else(|| "Movie Party".to_string());
        let pid_submit = clean_pid.clone();
        let api_submit = api.clone();

        return rsx! {
            div { class: "party-join-backdrop",
                div { class: "party-join-card",
                    div { class: "party-join-top",
                        button {
                            class: "stream-back-btn",
                            r#type: "button",
                            title: "Back to Home",
                            aria_label: "Back to Home",
                            onclick: move |_| {
                                nav.push(Route::Home {});
                            },
                            Icon { kind: IconKind::ChevronLeft, size: 16 }
                            span { "Back" }
                        }
                        div { class: "party-join-badge",
                            span { class: "live-dot-red" }
                            span { "Movie Party • #{clean_pid}" }
                        }
                    }
                    h1 { class: "party-join-title", "{movie_title}" }
                    p { class: "party-join-sub",
                        "Stream-only guest session • Join code expires in {mins:02}:{secs:02}. Only the host controls Play, Pause, and Seek."
                    }

                    if let Some(err) = join_err.read().as_ref() {
                        div { class: "alert-banner error", style: "margin-bottom: 14px;",
                            Icon { kind: IconKind::Alert, size: 16 }
                            span { "{err}" }
                        }
                    }

                    div { class: "party-otp-form",
                        label { class: "field-label", "Enter 6-Digit Party OTP" }
                        input {
                            class: "party-otp-input",
                            r#type: "tel",
                            placeholder: "000000",
                            value: "{join_otp}",
                            oninput: move |e| {
                                let digits: String = e.value().chars().filter(|c| c.is_ascii_digit()).take(6).collect();
                                join_otp.set(digits);
                            },
                        }
                        button {
                            class: "button primary",
                            style: "width: 100%; justify-content: center;",
                            disabled: joining() || join_otp.read().len() != 6,
                            onclick: move |_| {
                                let otp_val = join_otp.read().clone();
                                let pid = pid_submit.clone();
                                let api = api_submit.clone();
                                joining.set(true);
                                join_err.set(None);
                                spawn(async move {
                                    match api.join_party(&pid, &otp_val, "").await {
                                        Ok(res) => {
                                            stream_url.set(res.stream_url);
                                            sync_state.set(Some(res.sync));
                                            authorized.set(true);
                                        }
                                        Err(e) => {
                                            if e.contains("410") {
                                                fatal_error.set(Some(
                                                    "This 5-minute Movie Party join code expired.".to_string(),
                                                ));
                                            } else {
                                                join_err.set(Some("Incorrect 6-digit OTP — check the host screen and try again.".to_string()));
                                            }
                                        }
                                    }
                                    joining.set(false);
                                });
                            },
                            if joining() { "Joining Party…" } else { "Join Movie Party" }
                        }
                    }

                    p { class: "muted", style: "margin-top: 12px; font-size: 0.8rem;",
                        "Have a QR Code instead? Scan the host's QR directly with your phone camera to join instantly."
                    }
                }
            }
        };
    }

    let video_src = stream_url.read().clone();
    let title_now = filename.read().clone();
    let vol_pct = local_volume();
    let muted_now = local_muted();

    rsx! {
        div { class: "stream-solo-shell party-guest-shell",
            div { class: "stream-solo-topbar",
                div { class: "stream-solo-title-wrap",
                    button {
                        class: "stream-back-btn",
                        r#type: "button",
                        title: "Back to Home",
                        aria_label: "Back to Home",
                        onclick: move |_| {
                            nav.push(Route::Home {});
                        },
                        Icon { kind: IconKind::ChevronLeft, size: 18 }
                        span { "Back" }
                    }
                    span { class: "stream-mode-chip party-chip", "Movie Party • #{clean_pid}" }
                    h2 { class: "stream-solo-title", "{title_now}" }
                }
                div { class: "stream-solo-actions",
                    if wake_active() {
                        span { class: "stream-wake-pill", "WakeLock Active" }
                    }
                    span { class: "stream-lock-note",
                        Icon { kind: IconKind::Lock, size: 13 }
                        span { "Host controls Play/Seek" }
                    }
                }
            }

            div { class: "stream-solo-stage",
                video {
                    id: "party-guest-video",
                    key: "{video_src}",
                    src: "{video_src}",
                    autoplay: true,
                    playsinline: true,
                    controls: false,
                    class: "stream-solo-video",
                    onclick: move |e| e.prevent_default(),
                    onerror: move |_| {
                        fatal_error.set(Some("Movie Party stream disconnected or host closed.".to_string()));
                    },
                }
            }

            // Guest Bottom Bar: YouTube-Style LIVE / Catch-Up Pill + Local Volume Only + Local Break Pause
            div { class: "party-guest-bar",
                button {
                    id: "party-live-pill",
                    class: "party-live-pill is-live",
                    title: "Click to sync directly to the host's live timestamp",
                    onclick: move |_| {
                        local_paused.set(false);
                        spawn(async move {
                            let _ = document::eval("if (window.__fastmojo_party_snap_live) window.__fastmojo_party_snap_live();");
                        });
                        toast.info("Synced to Host LIVE timestamp");
                    },
                    span { id: "party-live-dot", class: "live-dot-red" }
                    span { id: "party-live-label", "LIVE" }
                }

                span { id: "party-time-readout", class: "party-time-readout", "00:00 / --:--" }

                div { class: "party-guest-right",
                    button {
                        class: if local_paused() { "button primary sm" } else { "button secondary sm" },
                        title: "Pause locally just on this device (does not pause the host)",
                        onclick: move |_| {
                            let next = !local_paused();
                            local_paused.set(next);
                            spawn(async move {
                                let _ = document::eval(&format!(
                                    "if (window.__fastmojo_party_toggle_local_pause) window.__fastmojo_party_toggle_local_pause({next});"
                                ));
                            });
                        },
                        if local_paused() { "Resume Local" } else { "Local Pause" }
                    }

                    button {
                        class: "icon-button sm",
                        title: if muted_now { "Unmute this device" } else { "Mute this device" },
                        onclick: move |_| {
                            let next = !local_muted();
                            local_muted.set(next);
                            spawn(async move {
                                let _ = document::eval(&format!(
                                    "let v = document.getElementById('party-guest-video'); if (v) v.muted = {next};"
                                ));
                            });
                        },
                        Icon { kind: if muted_now || vol_pct == 0 { IconKind::VolumeMute } else { IconKind::Volume }, size: 16 }
                    }

                    input {
                        class: "party-vol-slider",
                        r#type: "range",
                        min: "0",
                        max: "100",
                        value: "{vol_pct}",
                        title: "Your Device Volume",
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse::<i32>() {
                                local_volume.set(v);
                                local_muted.set(v == 0);
                                let fvol = (v as f64) / 100.0;
                                spawn(async move {
                                    let _ = document::eval(&format!(
                                        "let v = document.getElementById('party-guest-video'); if (v) {{ v.volume = {fvol}; v.muted = {}; }}",
                                        v == 0
                                    ));
                                });
                            }
                        },
                    }
                    span { class: "party-vol-pct", "{vol_pct}%" }

                    button {
                        class: "icon-button sm",
                        title: "Fullscreen",
                        onclick: move |_| {
                            spawn(async move {
                                let _ = document::eval(
                                    "let v = document.getElementById('party-guest-video'); if (v && v.requestFullscreen) v.requestFullscreen().catch(()=>{});",
                                );
                            });
                        },
                        Icon { kind: IconKind::Maximize, size: 16 }
                    }
                }
            }
        }
    }
}
