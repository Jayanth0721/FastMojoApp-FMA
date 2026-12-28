//! Pure formatting, sorting, and localStorage preference helpers shared by the Media page.

use super::media::MediaCategory;
use crate::api::types::{LocalFolderItem, LocalMediaFolder};
use crate::api::MediaFile;

pub(super) fn category_name(cat: MediaCategory) -> &'static str {
    match cat {
        MediaCategory::All => "All",
        MediaCategory::Video => "Video",
        MediaCategory::Audio => "Audio",
        MediaCategory::Image => "Image",
    }
}

pub(super) fn category_rank(cat: MediaCategory) -> u8 {
    match cat {
        MediaCategory::Video => 0,
        MediaCategory::Audio => 1,
        MediaCategory::Image => 2,
        MediaCategory::All => 3,
    }
}

pub(super) fn format_meta(file: &MediaFile) -> String {
    let mut parts = Vec::new();
    if let (Some(w), Some(h)) = (file.width, file.height) {
        if h >= 2160 {
            parts.push("4K UHD".to_string());
        } else if h >= 1440 {
            parts.push("2K QHD".to_string());
        } else if h >= 1080 {
            parts.push("1080p FHD".to_string());
        } else if h >= 720 {
            parts.push("720p HD".to_string());
        }
        parts.push(format!("{w}×{h}"));
    }
    if let Some(dur) = file.duration {
        parts.push(format_duration(dur));
    }
    if let Some(c) = file.codec.as_ref() {
        parts.push(c.clone());
    }
    parts.join(" • ")
}

pub(super) fn format_duration(sec: f64) -> String {
    let total = sec.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub(super) fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct LfViewPrefs {
    pub(super) view_mode: String, // "all", "files", "folders"
    pub(super) grid: bool,
    pub(super) sort_by: String, // "title", "date", "length", "size", "resolution", "type"
    pub(super) ascending: bool,
    pub(super) show_thumb: bool,
    pub(super) show_length: bool,
    pub(super) show_ext: bool,
    pub(super) show_resolution: bool,
    pub(super) show_size: bool,
    pub(super) show_date: bool,
    pub(super) length_on_thumb: bool,
    pub(super) show_hidden: bool,
    pub(super) recognize_nomedia: bool,
}

impl Default for LfViewPrefs {
    fn default() -> Self {
        Self {
            view_mode: "all".to_string(),
            grid: false,
            sort_by: "title".to_string(),
            ascending: true,
            show_thumb: true,
            show_length: true,
            show_ext: true,
            show_resolution: true,
            show_size: true,
            show_date: false,
            length_on_thumb: true,
            show_hidden: false,
            recognize_nomedia: true,
        }
    }
}

#[cfg(target_arch = "wasm32")]
const LF_PREFS_STORAGE_KEY: &str = "fma_lf_view_prefs";
#[cfg(target_arch = "wasm32")]
const RECENTLY_PLAYED_KEY: &str = "fma_recently_played";

pub(super) fn load_recently_played() -> Vec<String> {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(Some(raw)) = storage.get_item(RECENTLY_PLAYED_KEY) {
                if let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) {
                    return parsed;
                }
            }
        }
    }
    Vec::new()
}

pub(super) fn save_recently_played(items: &[String]) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(raw) = serde_json::to_string(items) {
                let _ = storage.set_item(RECENTLY_PLAYED_KEY, &raw);
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = items;
    }
}

pub(super) fn load_lf_prefs() -> LfViewPrefs {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(Some(raw)) = storage.get_item(LF_PREFS_STORAGE_KEY) {
                if let Ok(parsed) = serde_json::from_str::<LfViewPrefs>(&raw) {
                    return parsed;
                }
            }
        }
    }
    LfViewPrefs::default()
}

pub(super) fn save_lf_prefs(prefs: &LfViewPrefs) {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            if let Ok(raw) = serde_json::to_string(prefs) {
                let _ = storage.set_item(LF_PREFS_STORAGE_KEY, &raw);
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = prefs;
    }
}

pub(super) fn strip_file_ext(name: &str) -> &str {
    name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name)
}

pub(super) fn format_epoch_date(epoch_sec: f64) -> String {
    if !epoch_sec.is_finite() || epoch_sec <= 0.0 {
        return String::new();
    }
    let days = (epoch_sec / 86400.0).floor() as i64;
    // Howard Hinnant's civil_from_days algorithm (UTC YYYY-MM-DD, zero extra deps).
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}

pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(&c) = ia.peek() {
                    if c.is_ascii_digit() {
                        na.push(c);
                        ia.next();
                    } else {
                        break;
                    }
                }
                let mut nb = String::new();
                while let Some(&c) = ib.peek() {
                    if c.is_ascii_digit() {
                        nb.push(c);
                        ib.next();
                    } else {
                        break;
                    }
                }
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                let len_ord = na.len().cmp(&nb.len());
                if len_ord != std::cmp::Ordering::Equal {
                    return len_ord;
                }
            }
            (Some(ca), Some(cb)) => {
                let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                ia.next();
                ib.next();
            }
        }
    }
}

pub(super) fn sort_local_folders(folders: &mut [LocalMediaFolder], key: &str, asc: bool) {
    folders.sort_by(|a, b| {
        let ord = match key {
            "size" => a.total_size.cmp(&b.total_size),
            "type" => a
                .kind
                .cmp(&b.kind)
                .then_with(|| natural_cmp(&a.name, &b.name)),
            _ => natural_cmp(&a.name, &b.name),
        };
        if asc {
            ord
        } else {
            ord.reverse()
        }
    });
}

pub(super) fn sort_local_items(items: &mut [LocalFolderItem], key: &str, asc: bool) {
    items.sort_by(|a, b| {
        let ord = match key {
            "date" => a
                .modified
                .unwrap_or(0.0)
                .partial_cmp(&b.modified.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal),
            "length" => a
                .duration
                .unwrap_or(0.0)
                .partial_cmp(&b.duration.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal),
            "size" => a.size.cmp(&b.size),
            "resolution" => {
                let pa = u64::from(a.width.unwrap_or(0)) * u64::from(a.height.unwrap_or(0));
                let pb = u64::from(b.width.unwrap_or(0)) * u64::from(b.height.unwrap_or(0));
                pa.cmp(&pb)
            }
            "type" => {
                let ea = a.name.rsplit('.').next().unwrap_or("").to_lowercase();
                let eb = b.name.rsplit('.').next().unwrap_or("").to_lowercase();
                a.category.cmp(&b.category).then_with(|| ea.cmp(&eb))
            }
            _ => natural_cmp(&a.name, &b.name),
        };
        if asc {
            ord
        } else {
            ord.reverse()
        }
    });
}

pub(super) fn format_gallery_header_date(modified_sec: Option<f64>) -> String {
    let Some(ts) = modified_sec.filter(|v| v.is_finite() && *v > 0.0) else {
        return "Gallery".to_string();
    };
    let now_sec = {
        #[cfg(target_arch = "wasm32")]
        {
            js_sys::Date::now() / 1000.0
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0)
        }
    };
    let day = (ts / 86_400.0).floor() as i64;
    let today = (now_sec / 86_400.0).floor() as i64;
    let diff = today.saturating_sub(day);
    if diff <= 0 {
        "Today".to_string()
    } else if diff == 1 {
        "Yesterday".to_string()
    } else {
        format_epoch_date(ts)
    }
}

pub(super) fn format_gallery_header_time(modified_sec: Option<f64>) -> String {
    let Some(ts) = modified_sec.filter(|v| v.is_finite() && *v > 0.0) else {
        return String::new();
    };
    #[cfg(target_arch = "wasm32")]
    {
        let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ts * 1000.0));
        let h24 = d.get_hours();
        let m = d.get_minutes();
        let suffix = if h24 >= 12 { "pm" } else { "am" };
        let h12 = match h24 % 12 {
            0 => 12,
            x => x,
        };
        format!("{h12}:{m:02} {suffix}")
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs = ts as i64;
        let sod = secs.rem_euclid(86_400);
        let h24 = sod / 3600;
        let m = (sod % 3600) / 60;
        let suffix = if h24 >= 12 { "pm" } else { "am" };
        let h12 = match h24 % 12 {
            0 => 12,
            x => x,
        };
        format!("{h12}:{m:02} {suffix}")
    }
}
