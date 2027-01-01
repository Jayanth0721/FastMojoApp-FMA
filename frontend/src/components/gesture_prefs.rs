use serde::{Deserialize, Serialize};

use crate::components::update_modal::{read_local_pref, write_local_pref};

pub const GESTURE_PREFS_KEY: &str = "fma_gesture_prefs";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GesturePrefs {
    /// Gallery lightbox horizontal swipe: `next_prev` | `off`
    #[serde(default = "default_gallery_swipe")]
    pub gallery_swipe: String,
    /// Gallery double-tap: `favorite` | `controls` | `off`
    #[serde(default = "default_gallery_double_tap")]
    pub gallery_double_tap: String,
    /// Video player horizontal swipe: `next_prev` | `seek` | `off`
    #[serde(default = "default_video_swipe_h")]
    pub video_swipe_h: String,
    /// Video player vertical swipe: `volume_brightness` | `volume` | `brightness` | `off`
    #[serde(default = "default_video_swipe_v")]
    pub video_swipe_v: String,
    /// Video player double-tap: `fullscreen` | `play_pause` | `seek` | `off`
    #[serde(default = "default_video_double_tap")]
    pub video_double_tap: String,
}

fn default_gallery_swipe() -> String {
    "next_prev".to_string()
}

fn default_gallery_double_tap() -> String {
    "favorite".to_string()
}

fn default_video_swipe_h() -> String {
    "next_prev".to_string()
}

fn default_video_swipe_v() -> String {
    "volume_brightness".to_string()
}

fn default_video_double_tap() -> String {
    "fullscreen".to_string()
}

impl Default for GesturePrefs {
    fn default() -> Self {
        Self {
            gallery_swipe: default_gallery_swipe(),
            gallery_double_tap: default_gallery_double_tap(),
            video_swipe_h: default_video_swipe_h(),
            video_swipe_v: default_video_swipe_v(),
            video_double_tap: default_video_double_tap(),
        }
    }
}

fn normalize(value: String, allowed: &[&str], fallback: String) -> String {
    if allowed.contains(&value.as_str()) {
        value
    } else {
        fallback
    }
}

impl GesturePrefs {
    /// Coerces any unknown/missing persisted values to safe defaults.
    pub fn normalized(mut self) -> Self {
        let defaults = Self::default();
        self.gallery_swipe = normalize(
            self.gallery_swipe,
            &["next_prev", "off"],
            defaults.gallery_swipe,
        );
        self.gallery_double_tap = normalize(
            self.gallery_double_tap,
            &["favorite", "controls", "off"],
            defaults.gallery_double_tap,
        );
        self.video_swipe_h = normalize(
            self.video_swipe_h,
            &["next_prev", "seek", "off"],
            defaults.video_swipe_h,
        );
        self.video_swipe_v = normalize(
            self.video_swipe_v,
            &["volume_brightness", "volume", "brightness", "off"],
            defaults.video_swipe_v,
        );
        self.video_double_tap = normalize(
            self.video_double_tap,
            &["fullscreen", "play_pause", "seek", "off"],
            defaults.video_double_tap,
        );
        self
    }
}

pub fn load_gesture_prefs() -> GesturePrefs {
    let Some(raw) = read_local_pref(GESTURE_PREFS_KEY) else {
        return GesturePrefs::default();
    };
    serde_json::from_str::<GesturePrefs>(&raw)
        .map(|p| p.normalized())
        .unwrap_or_default()
}

pub fn save_gesture_prefs(prefs: &GesturePrefs) {
    if let Ok(json) = serde_json::to_string(prefs) {
        write_local_pref(GESTURE_PREFS_KEY, &json);
    }
}
