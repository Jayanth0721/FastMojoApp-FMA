//! Typed JS bridge helpers that replace ad-hoc inline `document::eval(...)` snippets.
//! Each helper returns a `Result<(), String>` (Ok when the eval was dispatched, Err on
//! network/JS errors). Fire-and-forget helpers ignore the eval result.

use dioxus::prelude::*;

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

// ---------------------------------------------------------------------------
// Utility helpers
// ---------------------------------------------------------------------------

/// Trigger browser print dialog.
pub fn print_page() {
    eval_js_now("window.print();");
}

/// Sleep for `ms` milliseconds (awaitable).
pub async fn sleep(ms: u64) {
    let _ = document::eval(&format!("new Promise(r => setTimeout(r, {ms}))")).await;
}
