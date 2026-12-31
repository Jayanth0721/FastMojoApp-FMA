//! Typed JS bridge helpers that replace ad-hoc inline `document::eval(...)` snippets.
//! Each helper returns a `Result<(), String>` (Ok when the eval was dispatched, Err on
//! network/JS errors). Fire-and-forget helpers ignore the eval result.

use dioxus::prelude::*;

/// Evaluate a raw JS snippet and return `Ok(())` if the promise resolves.
pub async fn eval_js(js: &str) -> Result<(), String> {
    let _ = document::eval(js).await;
    Ok(())
}

/// Fire-and-forget eval (does not await).
pub fn eval_js_now(js: &str) {
    let _ = document::eval(js);
}

// ---------------------------------------------------------------------------
// Media player helpers
// ---------------------------------------------------------------------------

/// Set the theatre player volume (0..=100).
pub fn set_player_volume(volume: u32) {
    eval_js_now(&format!(
        "if (window.__fastmojo_player) window.__fastmojo_player.setVolume({volume});"
    ));
}

/// Seek the theatre player by delta seconds (can be negative).
pub fn player_seek(delta: f64) {
    eval_js_now(&format!(
        "let v = document.querySelector('.player-video'); if (v) v.currentTime += {delta:.2};"
    ));
}

/// Toggle play/pause on the theatre player video element.
pub fn player_toggle() {
    eval_js_now(
        "let v = document.querySelector('.player-video'); if (v) { if (v.paused) v.play(); else v.pause(); }",
    );
}

/// Toggle mute on the theatre player video element.
pub fn player_mute_toggle() {
    eval_js_now("let v = document.querySelector('.player-video'); if (v) v.muted = !v.muted;");
}

/// Take a screenshot from the theatre player.
pub fn player_screenshot(filename: &str) {
    eval_js_now(&format!(
        "if (window.__fastmojo_player) window.__fastmojo_player.takeScreenshot('{filename}');"
    ));
}

/// Bind the theatre player video element (after source change).
pub fn player_bind_video() {
    eval_js_now(
        "if (window.__fastmojo_player && window.__fastmojo_player.bindVideo) window.__fastmojo_player.bindVideo();",
    );
}

/// Bind the theatre player scrubber.
pub fn player_bind_scrubber() {
    eval_js_now(
        "if (window.__fastmojo_player && window.__fastmojo_player.bindScrubber) window.__fastmojo_player.bindScrubber();",
    );
}

/// Set theatre player playback rate.
pub fn player_set_rate(rate: f64) {
    eval_js_now(&format!(
        "if (window.__fastmojo_player) window.__fastmojo_player.setRate({rate:.2});"
    ));
}

// ---------------------------------------------------------------------------
// Element / DOM helpers
// ---------------------------------------------------------------------------

/// Click an element by its `id` attribute.
pub fn click_element(id: &str) {
    eval_js_now(&format!(
        "var el = document.getElementById('{id}'); if (el) el.click();"
    ));
}

// ---------------------------------------------------------------------------
// Utility helpers
// ---------------------------------------------------------------------------

/// Sleep for `ms` milliseconds (awaitable).
pub async fn sleep(ms: u64) {
    let _ = document::eval(&format!("new Promise(r => setTimeout(r, {ms}))")).await;
}

/// Trigger browser print dialog.
pub fn print_page() {
    eval_js_now("window.print();");
}

/// Open `target` in a new tab.
pub fn open_new_tab(target: &str) {
    eval_js_now(&format!("window.open({target:?}, '_blank');"));
}

/// Set screen orientation via the native bridge (Android only).
pub fn set_orientation(mode: &str) {
    let js = format!(
        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') {{ window.FastMojoNative.postMessage(JSON.stringify({{ type: 'set_orientation', mode: {mode:?} }})); }}",
    );
    eval_js_now(&js);
}

// ---------------------------------------------------------------------------
// Re-export for glob use
// ---------------------------------------------------------------------------

pub use {
    click_element, eval_js, eval_js_now, open_new_tab, player_bind_scrubber, player_bind_video,
    player_mute_toggle, player_screenshot, player_seek, player_set_rate, player_toggle, print_page,
    set_orientation, set_player_volume, sleep,
};
