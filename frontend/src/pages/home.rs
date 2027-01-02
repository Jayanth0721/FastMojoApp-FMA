use dioxus::html::{FileData, HasFileData};
use dioxus::prelude::*;

use crate::api::use_api_client;
use crate::app::{HandoffState, HomeStatsState, Route};
use crate::components::icons::{Icon, IconKind};
use crate::components::toast::use_toast;
use crate::path_display::friendly_storage_path;

#[derive(Clone, PartialEq)]
struct RecentEntry {
    name: String,
    kind: &'static str, // "converted" or "media"
    ext: String,
    size: u64,
}

fn get_available_targets(filename: &str) -> Vec<&'static str> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "pdf" => vec!["docx", "pptx", "txt"],
        "docx" | "doc" => vec!["pdf", "pptx", "txt", "md"],
        "pptx" | "ppt" => vec!["pdf", "docx", "txt", "md"],
        "txt" => vec!["pdf", "pptx", "docx", "md"],
        "md" => vec!["pdf", "pptx", "docx", "html", "txt"],
        "png" => vec!["webp", "jpg", "pdf", "bmp", "ico"],
        "jpg" | "jpeg" => vec!["webp", "png", "pdf", "bmp", "ico"],
        "webp" => vec!["png", "jpg", "pdf", "bmp", "ico"],
        "bmp" => vec!["png", "webp", "jpg", "pdf", "ico"],
        "tiff" => vec!["png", "webp", "jpg", "pdf"],
        "gif" => vec!["png", "webp", "jpg", "pdf", "mp4"],
        "ico" => vec!["png", "webp", "jpg"],
        "csv" => vec!["xlsx", "json", "html"],
        "json" => vec!["csv", "txt"],
        "mp4" | "mkv" | "mov" | "avi" | "webm" => vec!["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a", "gif", "mp4"],
        "mp3" => vec!["wav", "aac", "flac", "ogg", "m4a", "mp4a", "opus"],
        "wav" => vec!["mp3", "aac", "flac", "ogg", "m4a", "mp4a", "opus"],
        "aac" => vec!["mp3", "wav", "flac", "ogg", "m4a", "mp4a", "opus"],
        "flac" => vec!["mp3", "wav", "aac", "ogg", "m4a", "mp4a", "opus"],
        "ogg" => vec!["mp3", "wav", "aac", "flac", "m4a", "mp4a", "opus"],
        "m4a" => vec!["mp3", "wav", "aac", "flac", "ogg", "mp4a", "opus"],
        "mp4a" => vec!["mp3", "wav", "aac", "flac", "ogg", "m4a", "opus"],
        "opus" => vec!["mp3", "wav", "aac", "flac", "ogg", "m4a", "mp4a"],
        _ => vec![],
    }
}

fn get_default_target(filename: &str) -> Option<&'static str> {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "pdf" => Some("docx"),
        "docx" | "doc" | "pptx" | "ppt" | "txt" | "md" => Some("pdf"),
        "png" | "bmp" | "tiff" => Some("jpg"),
        "jpg" | "jpeg" | "webp" | "ico" | "gif" => Some("png"),
        "csv" => Some("xlsx"),
        "json" => Some("csv"),
        "mp4" | "mkv" | "mov" | "avi" | "webm" => Some("mp3"),
        "mp3" => Some("wav"),
        "wav" | "aac" | "flac" | "ogg" | "m4a" | "mp4a" | "opus" => Some("mp3"),
        _ => None,
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "Local".to_string();
    }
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

fn format_storage_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes < 1024u64 * 1024 * 1024 * 1024 {
        let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        if gb >= 100.0 {
            format!("{gb:.0} GB")
        } else {
            format!("{gb:.1} GB")
        }
    } else {
        format!("{:.2} TB", bytes as f64 / (1024.0 * 1024.0 * 1024.0 * 1024.0))
    }
}

/// Snaps usable Android `/data` partition size (e.g. 235 GB) up to the marketed OEM hardware tier
/// (32, 64, 128, 256, 512, 1024 GB) when within 82%–100%, matching phone "My Files" & Settings.
fn nominal_phone_total_bytes(total_bytes: u64) -> u64 {
    const GB: u64 = 1_000_000_000;
    for tier_gb in [32u64, 64, 128, 256, 512, 1024, 2048] {
        let tier = tier_gb * GB;
        if total_bytes <= tier && total_bytes >= (tier * 82) / 100 {
            return tier;
        }
    }
    total_bytes
}

/// Formats disk bytes matching OS convention: decimal SI (1000-based) on Android OEM storage,
/// binary (1024-based) on Windows/desktop so values match File Explorer (`308 GB`, `173 GB free`).
fn format_disk_bytes_mode(bytes: u64, decimal_si: bool) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    let unit = if decimal_si { 1000.0 } else { 1024.0 };
    let kb = unit;
    let mb = unit * unit;
    let gb = unit * unit * unit;
    let tb = unit * unit * unit * unit;
    let b = bytes as f64;
    if b < kb {
        format!("{bytes} B")
    } else if b < mb {
        format!("{:.1} KB", b / kb)
    } else if b < gb {
        format!("{:.1} MB", b / mb)
    } else if b < tb {
        let g = b / gb;
        if g >= 100.0 {
            format!("{g:.0} GB")
        } else {
            format!("{g:.1} GB")
        }
    } else {
        format!("{:.2} TB", b / tb)
    }
}

fn format_disk_bytes(bytes: u64) -> String {
    format_disk_bytes_mode(bytes, false)
}

/// Crisp isometric blueprint wireframe icons for Quick Actions matching `blueprint.rs`.
fn iso_qa_icon(kind: &str) -> Element {
    match kind {
        // 01: Isometric cinema display with cyan play triangle
        "media" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "56",
                height: "56",
                fill: "none",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                // Base plinth
                polygon { points: "10,43 32,55 54,43 32,31", fill: "#0e1522", stroke: "#64748b", stroke_width: "1.4" }
                polygon { points: "10,43 32,55 32,59 10,47", fill: "#0b0f16", stroke: "#94a3b8", stroke_width: "1.4" }
                polygon { points: "32,55 54,43 54,47 32,59", fill: "#090d14", stroke: "#94a3b8", stroke_width: "1.4" }
                // Slanted screen frame
                polygon { points: "16,18 48,8 48,34 16,44", fill: "#0d1420", stroke: "#f8fafc", stroke_width: "1.9" }
                polygon { points: "20,21 44,13.5 44,31 20,38.5", fill: "#0a1019", stroke: "#475569", stroke_width: "1.2" }
                // Cyan play triangle
                polygon { points: "28,23.5 38,23.5 28,33", fill: "rgba(56,189,248,0.16)", stroke: "#38bdf8", stroke_width: "2" }
            }
        },
        // 02: Isometric stacked floating layers with cyan top sheet
        "convert" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "56",
                height: "56",
                fill: "none",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                // Bottom layer
                polygon { points: "32,33 54,44 32,55 10,44", fill: "#0e1522", stroke: "#64748b", stroke_width: "1.4" }
                // Middle white layer
                polygon { points: "32,22 54,33 32,44 10,33", fill: "#0b0f16", stroke: "#f8fafc", stroke_width: "1.8" }
                // Top cyan floating layer
                polygon { points: "32,10 52,20 32,30 12,20", fill: "#0c1824", stroke: "#38bdf8", stroke_width: "2" }
                // Document lines inside top sheet
                line { x1: "23", y1: "19", x2: "41", y2: "19", stroke: "#94a3b8", stroke_width: "1.5" }
                line { x1: "26", y1: "23", x2: "38", y2: "23", stroke: "#e2e8f0", stroke_width: "1.5" }
                // Tiny upward chevron accent
                path { d: "M29 7.5L32 4.5L35 7.5", stroke: "#38bdf8", stroke_width: "1.8" }
            }
        },
        // 03: Isometric vault notebook / secure knowledge cube
        "vault" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "56",
                height: "56",
                fill: "none",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                // Back cube depth
                polygon { points: "32,10 52,21 52,44 32,55 12,44 12,21", fill: "#0d1420", stroke: "#f8fafc", stroke_width: "1.8" }
                // Center vertical divider & top crease
                path { d: "M12,21 L32,32 L52,21", stroke: "#f8fafc", stroke_width: "1.6" }
                line { x1: "32", y1: "32", x2: "32", y2: "55", stroke: "#64748b", stroke_width: "1.4" }
                // Ruled note lines on right face
                line { x1: "37", y1: "36", x2: "47", y2: "30.5", stroke: "#94a3b8", stroke_width: "1.4" }
                line { x1: "37", y1: "42", x2: "45", y2: "37.5", stroke: "#64748b", stroke_width: "1.4" }
                // Cyan keyhole emblem on left face
                circle { cx: "22", cy: "37", r: "4", fill: "rgba(56,189,248,0.14)", stroke: "#38bdf8", stroke_width: "1.9" }
                line { x1: "22", y1: "41", x2: "22", y2: "45", stroke: "#38bdf8", stroke_width: "1.9" }
            }
        },
        // 04: Clean isometric open folder with peeking sheets & cyan top lip
        "files" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "56",
                height: "56",
                fill: "none",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                // Back folder plate with raised left tab
                path {
                    d: "M10 18 L24 18 L28 23 L50 23 Q53 23 53 26 L53 47 Q53 50 50 50 L13 50 Q10 50 10 47 Z",
                    fill: "#0c121d",
                    stroke: "#64748b",
                    stroke_width: "1.6",
                }
                // Back peeking document sheet
                rect {
                    x: "17",
                    y: "14",
                    width: "26",
                    height: "19",
                    rx: "2.5",
                    transform: "rotate(-5 30 23)",
                    fill: "#172334",
                    stroke: "#94a3b8",
                    stroke_width: "1.3",
                }
                // Front peeking document sheet with cyan text lines
                rect {
                    x: "20",
                    y: "16",
                    width: "28",
                    height: "20",
                    rx: "2.5",
                    fill: "#e2e8f0",
                    stroke: "#f8fafc",
                    stroke_width: "1.2",
                }
                line { x1: "25", y1: "22", x2: "39", y2: "22", stroke: "#38bdf8", stroke_width: "2" }
                line { x1: "25", y1: "26.5", x2: "34", y2: "26.5", stroke: "#64748b", stroke_width: "1.6" }
                // Front angled folder flap
                path {
                    d: "M8 31 Q8 28 11 28 L53 28 Q56 28 56 31 L53 47 Q52.5 50 49.5 50 L14.5 50 Q11.5 50 11 47 Z",
                    fill: "#0d1420",
                    stroke: "#f8fafc",
                    stroke_width: "1.8",
                }
                // Crisp cyan top lip accent across front flap
                line { x1: "12", y1: "32.5", x2: "52", y2: "32.5", stroke: "#38bdf8", stroke_width: "2" }
                // Minimal latch / handle dot
                line { x1: "26", y1: "41", x2: "38", y2: "41", stroke: "#94a3b8", stroke_width: "1.8" }
            }
        },
        // 04b: Isometric vice-press compress icon
        "compress" => crate::pages::compress::compress_iso_icon(56),
        // 05: Isometric twin server rack towers with cyan sync link
        _ => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "56",
                height: "56",
                fill: "none",
                stroke_linecap: "round",
                stroke_linejoin: "round",
                // Left taller server tower
                polygon { points: "14,20 26,13 38,20 26,27", fill: "#111a28", stroke: "#f8fafc", stroke_width: "1.6" }
                polygon { points: "14,20 26,27 26,51 14,44", fill: "#0b0f16", stroke: "#f8fafc", stroke_width: "1.6" }
                polygon { points: "26,27 38,20 38,44 26,51", fill: "#0e1522", stroke: "#94a3b8", stroke_width: "1.4" }
                line { x1: "17", y1: "28", x2: "23", y2: "31.5", stroke: "#64748b", stroke_width: "1.4" }
                line { x1: "17", y1: "34", x2: "23", y2: "37.5", stroke: "#64748b", stroke_width: "1.4" }
                // Right shorter server tower
                polygon { points: "32,29 42,23 52,29 42,35", fill: "#111a28", stroke: "#f8fafc", stroke_width: "1.6" }
                polygon { points: "32,29 42,35 42,54 32,48", fill: "#0b0f16", stroke: "#f8fafc", stroke_width: "1.6" }
                polygon { points: "42,35 52,29 52,48 42,54", fill: "#0e1522", stroke: "#94a3b8", stroke_width: "1.4" }
                line { x1: "35", y1: "37", x2: "39", y2: "39.5", stroke: "#64748b", stroke_width: "1.4" }
                // Cyan sync node link
                line { x1: "8", y1: "38", x2: "14", y2: "34", stroke: "#38bdf8", stroke_width: "1.6" }
                circle { cx: "8", cy: "38", r: "2.8", fill: "#0b0f16", stroke: "#38bdf8", stroke_width: "1.8" }
                circle { cx: "14", cy: "49", r: "2.4", fill: "#0b0f16", stroke: "#38bdf8", stroke_width: "1.6" }
            }
        },
    }
}

/// Crisp flat-shaded isometric 3D icons matching the user's `media player.png` reference.
fn iso_storage_icon(kind: &str) -> Element {
    match kind {
        // Isometric cinema camcorder directly modeled after `media player.png`
        "video" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                // Body left face
                polygon { points: "12,26 32,37 32,53 12,42", fill: "#4f7df3" }
                // Body top face
                polygon { points: "12,26 28,17 48,28 32,37", fill: "#7098ff" }
                // Body right/front face
                polygon { points: "32,37 48,28 48,44 32,53", fill: "#385ec9" }
                // Cyan viewfinder LCD screen on left side
                polygon { points: "16,32 24,36.5 24,42.5 16,38", fill: "#67e8f9" }
                // Handle & boom mic
                polygon { points: "22,23 30,18.5 34,20.8 26,25.3", fill: "#cbd5e1" }
                polygon { points: "30,18.5 39,23.5 39,26 30,21", fill: "#94a3b8" }
                polygon { points: "32,21 35,22.7 35,31 32,29.3", fill: "#b0b8c5" }
                polygon { points: "39,21 47,16.5 55,21 47,25.5", fill: "#9ca3af" }
                polygon { points: "39,21 47,25.5 47,31.5 39,27", fill: "#7c8594" }
                polygon { points: "47,25.5 55,21 55,27 47,31.5", fill: "#64748b" }
                // Flared lens hood
                polygon { points: "42,39 54,32 54,48 42,51", fill: "#4a74e6" }
                polygon { points: "45,40.5 52,36.5 52,45.5 45,48.5", fill: "#2e4fa8" }
            }
        },
        // Isometric photo gallery frame
        "photo" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                // Back stacked card
                polygon { points: "16,22 40,10 54,18 30,30", fill: "#93c5fd" }
                polygon { points: "30,30 54,18 54,38 30,50", fill: "#3b82f6" }
                // Front photo card
                polygon { points: "10,28 34,16 50,25 26,37", fill: "#60a5fa" }
                polygon { points: "10,28 26,37 26,53 10,44", fill: "#2563eb" }
                polygon { points: "26,37 50,25 50,41 26,53", fill: "#1d4ed8" }
                // Sky & mountains inside front face
                polygon { points: "13,32 23,37.8 23,49 13,43.2", fill: "#e0f2fe" }
                polygon { points: "13,40 17,37 21,42 23,41 23,49 13,43.2", fill: "#0284c7" }
                circle { cx: "16.5", cy: "36", r: "1.8", fill: "#facc15" }
            }
        },
        // Isometric stacked documents
        "document" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                // Bottom sheet
                polygon { points: "14,40 34,29 50,38 30,49", fill: "#e2e8f0" }
                polygon { points: "14,40 30,49 30,53 14,44", fill: "#cbd5e1" }
                polygon { points: "30,49 50,38 50,42 30,53", fill: "#94a3b8" }
                // Middle sheet
                polygon { points: "14,32 34,21 50,30 30,41", fill: "#f8fafc" }
                polygon { points: "14,32 30,41 30,45 14,36", fill: "#e2e8f0" }
                polygon { points: "30,41 50,30 50,34 30,45", fill: "#cbd5e1" }
                // Top sheet with rose PDF header stripe
                polygon { points: "14,23 34,12 50,21 30,32", fill: "#fff1f2" }
                polygon { points: "22,18.6 34,12 42,16.5 30,23.1", fill: "#f43f5e" }
                polygon { points: "14,23 30,32 30,36 14,27", fill: "#e11d48" }
                polygon { points: "30,32 50,21 50,25 30,36", fill: "#be123c" }
            }
        },
        // Isometric audio speaker cube
        "audio" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                polygon { points: "14,24 32,14 50,24 32,34", fill: "#fcd34d" }
                polygon { points: "14,24 32,34 32,54 14,44", fill: "#f59e0b" }
                polygon { points: "32,34 50,24 50,44 32,54", fill: "#d97706" }
                // Speaker cone on left face
                ellipse { cx: "23", cy: "40", rx: "5.8", ry: "7.2", fill: "#78350f", transform: "rotate(-26 23 40)" }
                ellipse { cx: "23", cy: "40", rx: "3.2", ry: "4", fill: "#1f2937", transform: "rotate(-26 23 40)" }
                circle { cx: "23", cy: "40", r: "1.4", fill: "#fde68a" }
                // Music note accent on right face
                path { d: "M40 31v10.5c-.8-.4-2-.2-2.6.5-.7.8-.6 2 .2 2.6.8.6 2 .5 2.7-.3.4-.4.6-1 .6-1.5V34l4-1.8v2.8l-4 1.6", fill: "#fef3c7" }
            }
        },
        // Isometric converter dual blocks
        "converted" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                // Left cube
                polygon { points: "10,30 22,23 34,30 22,37", fill: "#6ee7b7" }
                polygon { points: "10,30 22,37 22,50 10,43", fill: "#10b981" }
                polygon { points: "22,37 34,30 34,43 22,50", fill: "#059669" }
                // Right cube
                polygon { points: "30,22 42,15 54,22 42,29", fill: "#a7f3d0" }
                polygon { points: "30,22 42,29 42,42 30,35", fill: "#34d399" }
                polygon { points: "42,29 54,22 54,35 42,42", fill: "#047857" }
                // Sync arrow bridge
                path { d: "M24 20l5-3 5 3-5 3-5-3z", fill: "#ecfdf5" }
                path { d: "M26 45h12l-3-3m3 3l-3 3", stroke: "#d1fae5", stroke_width: "2.2", stroke_linecap: "round", stroke_linejoin: "round" }
            }
        },
        // Isometric recycle bin / trash can
        "trash" => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                // Bin body (left & right faces)
                polygon { points: "16,24 32,33 32,53 16,44", fill: "#64748b" }
                polygon { points: "32,33 48,24 48,44 32,53", fill: "#475569" }
                // Vertical ribs
                polygon { points: "21,31 23,32.2 23,46.2 21,45", fill: "#94a3b8" }
                polygon { points: "26.5,34.2 28.5,35.4 28.5,49.4 26.5,48.2", fill: "#94a3b8" }
                polygon { points: "35.5,35.4 37.5,34.2 37.5,48.2 35.5,49.4", fill: "#334155" }
                polygon { points: "41,32.2 43,31 43,45 41,46.2", fill: "#334155" }
                // Top lid
                polygon { points: "13,20 32,10 51,20 32,30", fill: "#cbd5e1" }
                polygon { points: "13,20 32,30 32,33.5 13,23.5", fill: "#94a3b8" }
                polygon { points: "32,30 51,20 51,23.5 32,33.5", fill: "#64748b" }
                // Lid handle
                polygon { points: "26,16.5 32,13.2 38,16.5 32,19.8", fill: "#e2e8f0" }
                polygon { points: "26,16.5 32,19.8 32,21.8 26,18.5", fill: "#94a3b8" }
            }
        },
        // Isometric notebook / vault binder
        _ => rsx! {
            svg {
                view_box: "0 0 64 64",
                width: "54",
                height: "54",
                fill: "none",
                polygon { points: "14,24 34,13 52,23 32,34", fill: "#fb7185" }
                polygon { points: "14,24 32,34 32,52 14,42", fill: "#e11d48" }
                polygon { points: "32,34 52,23 52,41 32,52", fill: "#fff1f2" }
                // Spine & pages lines
                polygon { points: "18,26 22,28.2 22,46.2 18,44", fill: "#9f1239" }
                polygon { points: "32,39 52,28 52,30 32,41", fill: "#fecdd3" }
                polygon { points: "32,44 52,33 52,35 32,46", fill: "#fecdd3" }
                // Ribbon bookmark
                polygon { points: "39,20 43,22.2 43,31 41,29.5 39,31", fill: "#facc15" }
            }
        },
    }
}

#[component]
pub fn Home() -> Element {
    let api = use_api_client();
    let mut handoff = use_context::<HandoffState>();
    let mut home_stats = use_context::<HomeStatsState>();
    let cached = home_stats.cache.peek().clone();
    let nav = use_navigator();
    let mut toast = use_toast();
    let mut recent_files = use_signal(Vec::<RecentEntry>::new);
    let mut media_total = use_signal(move || cached.media_total);
    let mut note_total = use_signal(move || cached.note_total);
    let mut storage_total = use_signal(move || cached.storage_total);
    let mut storage_free = use_signal(move || cached.storage_free);
    let mut storage_used = use_signal(move || cached.storage_used);
    let mut storage_is_android = use_signal(|| false);
    let mut active_drive_id = use_signal(String::new);
    let mut storage_root_label = use_signal(move || cached.storage_root_label.clone());
    let mut workspace_root = use_signal(move || cached.workspace_root.clone());
    let mut video_count = use_signal(move || cached.video_count);
    let mut video_bytes = use_signal(move || cached.video_bytes);
    let mut audio_count = use_signal(move || cached.audio_count);
    let mut audio_bytes = use_signal(move || cached.audio_bytes);
    let mut image_count = use_signal(move || cached.image_count);
    let mut image_bytes = use_signal(move || cached.image_bytes);
    let mut document_count = use_signal(move || cached.document_count);
    let mut document_bytes = use_signal(move || cached.document_bytes);
    let mut converted_count = use_signal(move || cached.converted_count);
    let mut converted_bytes = use_signal(move || cached.converted_bytes);
    let mut trash_count = use_signal(|| 0usize);
    let mut trash_bytes = use_signal(|| 0u64);
    let mut recent_preview = use_signal(|| None::<(String, String, u64)>);
    let mut local_media_status = use_signal(|| None::<String>);
    let mut all_files_needed = use_signal(|| false);
    let mut drives_modal_open = use_signal(|| false);
    let mut drives_list = use_signal(Vec::<crate::api::types::FsRoot>::new);
    let mut drives_loading = use_signal(|| false);
    let mut largest_files = use_signal(Vec::<crate::api::types::FsEntry>::new);
    let mut largest_loading = use_signal(|| false);
    let api_drives = api.clone();

    // Quick File Convert state
    let mut quick_file = use_signal(|| None::<FileData>);
    let mut quick_name = use_signal(String::new);
    let mut quick_target = use_signal(|| None::<String>);
    let mut quick_dragging = use_signal(|| false);
    let mut quick_converting = use_signal(|| false);
    let mut quick_result = use_signal(|| None::<(String, String)>);

    use_effect(move || {
        spawn(async move {
            let _ = document::eval("if (window.__fastmojo_motion) window.__fastmojo_motion.heroSequence();");
        });
    });

    let api_init = api.clone();
    use_effect(move || {
        let api = api_init.clone();
        spawn(async move {
            let mut merged: Vec<RecentEntry> = Vec::new();
            if let Ok(roots) = api.fs_roots().await {
                workspace_root.set(roots.default_path.clone());
                let all_drives: Vec<crate::api::types::FsRoot> = roots
                    .roots
                    .iter()
                    .filter(|r| r.kind == "drive" && r.total_bytes.unwrap_or(0) > 0)
                    .cloned()
                    .collect();
                drives_list.set(all_drives.clone());
                let ws = roots.default_path.to_lowercase();
                let chosen = all_drives
                    .iter()
                    .filter(|r| ws.starts_with(&r.path.to_lowercase()))
                    .max_by_key(|r| r.path.len())
                    .or_else(|| all_drives.first());
                if let Some(root) = chosen {
                    let raw_total = root.total_bytes.unwrap_or(0);
                    let free = root.free_bytes.unwrap_or(0).min(raw_total);
                    let is_android_internal = root.id == "drive:internal"
                        || root.path == "/storage/emulated/0"
                        || root.path == "/sdcard";
                    storage_is_android.set(is_android_internal);
                    active_drive_id.set(root.id.clone());
                    let total = if is_android_internal {
                        nominal_phone_total_bytes(raw_total)
                    } else {
                        raw_total
                    };
                    storage_total.set(total);
                    storage_free.set(free);
                    storage_used.set(total.saturating_sub(free));
                    let label = if !root.name.trim().is_empty() {
                        root.name.clone()
                    } else {
                        friendly_storage_path(&root.path)
                    };
                    storage_root_label.set(label);
                }
            }
            if let Ok(conv) = api.list_converted().await {
                converted_count.set(conv.files.len());
                converted_bytes.set(conv.files.iter().map(|f| f.size).sum());
                for f in conv.files.into_iter().take(4) {
                    let ext = f.filename.rsplit('.').next().unwrap_or("FILE").to_uppercase();
                    merged.push(RecentEntry {
                        name: f.filename,
                        kind: "converted",
                        ext,
                        size: f.size,
                    });
                }
            }
            if let Ok(list) = api.list_media().await {
                media_total.set(list.video.len() + list.audio.len() + list.image.len());
                for m in list.video.into_iter().chain(list.audio).chain(list.image).take(4) {
                    let ext = m.name.rsplit('.').next().unwrap_or("MEDIA").to_uppercase();
                    merged.push(RecentEntry {
                        name: m.name,
                        kind: "media",
                        ext,
                        size: m.size,
                    });
                }
            }
            if let Ok(counts) = api.fs_category_counts().await {
                image_count.set(counts.image.count);
                image_bytes.set(counts.image.bytes);
                video_count.set(counts.video.count);
                video_bytes.set(counts.video.bytes);
                audio_count.set(counts.audio.count);
                audio_bytes.set(counts.audio.bytes);
                document_count.set(counts.document.count);
                document_bytes.set(counts.document.bytes);
            }
            // Android MediaStore fallback: scoped storage can block raw directory scans, so merge local folder totals.
            match api.list_local_folders().await {
                Ok(lf) => {
                    all_files_needed.set(lf.all_files_required);
                    if lf.permission_required {
                        local_media_status.set(Some(
                            "Media permission needed — grant Photos/Videos/Audio access to show counts.".to_string(),
                        ));
                    } else if let Some(err) = lf.error.filter(|s| !s.trim().is_empty()) {
                        local_media_status.set(Some(format!("Media scan error: {err}")));
                    } else {
                        local_media_status.set(None);
                    }
                    if lf.supported {
                        let mut img_c = 0usize;
                        let mut img_b = 0u64;
                        let mut vid_c = 0usize;
                        let mut vid_b = 0u64;
                        let mut aud_c = 0usize;
                        let mut aud_b = 0u64;
                        let mut doc_c = 0usize;
                        let mut doc_b = 0u64;
                        for folder in lf.folders {
                            match folder.kind.to_lowercase().as_str() {
                                "image" | "images" | "photo" | "photos" => {
                                    img_c += folder.count;
                                    img_b = img_b.saturating_add(folder.total_size);
                                }
                                "video" | "videos" => {
                                    vid_c += folder.count;
                                    vid_b = vid_b.saturating_add(folder.total_size);
                                }
                                "audio" | "music" => {
                                    aud_c += folder.count;
                                    aud_b = aud_b.saturating_add(folder.total_size);
                                }
                                "document" | "documents" | "doc" => {
                                    doc_c += folder.count;
                                    doc_b = doc_b.saturating_add(folder.total_size);
                                }
                                _ => {}
                            }
                        }
                        if img_c > image_count() {
                            image_count.set(img_c);
                            image_bytes.set(img_b);
                        }
                        if vid_c > video_count() {
                            video_count.set(vid_c);
                            video_bytes.set(vid_b);
                        }
                        if aud_c > audio_count() {
                            audio_count.set(aud_c);
                            audio_bytes.set(aud_b);
                        }
                        if doc_c > document_count() {
                            document_count.set(doc_c);
                            document_bytes.set(doc_b);
                        }
                    }
                }
                Err(err) => {
                    local_media_status.set(Some(format!("Local media check failed: {err}")));
                }
            }
            if let Ok(items) = api.list_vault().await {
                note_total.set(count_notes(&items));
            }
            if let Ok(tr) = api.fs_trash_list().await {
                trash_count.set(tr.items.len());
                trash_bytes.set(tr.total_bytes);
            }
            home_stats.cache.set(crate::app::HomeStatsCache {
                media_total: media_total(),
                note_total: note_total(),
                storage_total: storage_total(),
                storage_free: storage_free(),
                storage_used: storage_used(),
                storage_root_label: storage_root_label(),
                workspace_root: workspace_root(),
                video_count: video_count(),
                video_bytes: video_bytes(),
                audio_count: audio_count(),
                audio_bytes: audio_bytes(),
                image_count: image_count(),
                image_bytes: image_bytes(),
                document_count: document_count(),
                document_bytes: document_bytes(),
                converted_count: converted_count(),
                converted_bytes: converted_bytes(),
            });
            merged.truncate(5);
            recent_files.set(merged);
        });
    });

    let current_quick_name = quick_name.read().clone();
    let available_targets = get_available_targets(&current_quick_name);
    let total_disk = storage_total();
    let free_disk = storage_free();
    let used_disk = storage_used();
    let has_disk = total_disk > 0;
    let storage_pct = if has_disk {
        ((used_disk as f64 / total_disk as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let workspace_path = workspace_root();
    let storage_display_path = if !storage_root_label().is_empty() {
        storage_root_label()
    } else {
        friendly_storage_path(&workspace_path)
    };
    let device_file_total = image_count() + video_count() + audio_count() + document_count();

    rsx! {
        div { class: "home-dashboard",
            // Storage Overview
            section { class: "home-section home-storage-section",
                div { class: "home-section-head",
                    h2 { "Storage" }
                    button {
                        class: "view-all-link",
                        r#type: "button",
                        style: "background: none; border: none; padding: 0; cursor: pointer;",
                        onclick: move |_| {
                            drives_modal_open.set(true);
                            drives_loading.set(true);
                            largest_loading.set(true);
                            let api_c = api_drives.clone();
                            spawn(async move {
                                let scan_root = match api_c.fs_roots().await {
                                    Ok(r) => {
                                        let root_pick = r
                                            .roots
                                            .iter()
                                            .find(|rt| rt.id == "drive:internal" || rt.path == "/storage/emulated/0" || rt.path == "/sdcard")
                                            .or_else(|| r.roots.iter().find(|rt| rt.kind == "drive" && !rt.path.trim().is_empty()))
                                            .map(|rt| rt.path.clone());
                                        let filtered: Vec<crate::api::types::FsRoot> = r
                                            .roots
                                            .into_iter()
                                            .filter(|rt| rt.kind == "drive" || rt.kind == "nas" || rt.total_bytes.unwrap_or(0) > 0)
                                            .collect();
                                        drives_list.set(filtered);
                                        root_pick
                                    }
                                    Err(_) => {
                                        drives_list.set(Vec::new());
                                        None
                                    }
                                };
                                drives_loading.set(false);
                                match api_c.fs_search("size:>10mb", scan_root.as_deref(), 50, false).await {
                                    Ok(res) => {
                                        let mut big: Vec<crate::api::types::FsEntry> = res
                                            .entries
                                            .into_iter()
                                            .filter(|e| !e.is_dir)
                                            .collect();
                                        big.sort_by(|a, b| b.size.cmp(&a.size));
                                        big.truncate(15);
                                        largest_files.set(big);
                                    }
                                    Err(_) => largest_files.set(Vec::new()),
                                }
                                largest_loading.set(false);
                            });
                        },
                        span { "Manage" }
                        Icon { kind: IconKind::ChevronRight, size: 14 }
                    }
                }

                div {
                    class: "home-storage-card",
                    role: "button",
                    tabindex: "0",
                    style: "cursor: pointer;",
                    onclick: move |_| {
                        nav.push(Route::Files {});
                    },
                    div { class: "home-storage-card-head",
                        div { class: "home-storage-title",
                            span { class: "home-storage-eyebrow", "All files" }
                            if !storage_display_path.is_empty() {
                                span { class: "home-storage-path", title: "{storage_display_path}", "{storage_display_path}" }
                            }
                        }
                        span { class: "home-storage-pct",
                            if has_disk { "{storage_pct:.0}% used" } else { "Unavailable" }
                        }
                    }
                    div { class: "home-storage-usage",
                        strong { class: "home-storage-used",
                            if has_disk { "{format_disk_bytes_mode(used_disk, storage_is_android())}" } else { "—" }
                        }
                        span { class: "home-storage-divider", "|" }
                        span { class: "home-storage-total",
                            if has_disk { "{format_disk_bytes_mode(total_disk, storage_is_android())}" } else { "—" }
                        }
                    }
                    div { class: "home-storage-bar",
                        div { class: "home-storage-bar-fill", style: "width: {storage_pct:.1}%;" }
                    }
                    div { class: "home-storage-meta",
                        span {
                            if has_disk { "{format_disk_bytes_mode(free_disk, storage_is_android())} free" } else { "Storage details unavailable" }
                        }
                        span { "{device_file_total} files on device · {converted_count()} converted · {note_total()} notes" }
                    }
                    if drives_list().len() > 1 {
                        div {
                            style: "display: flex; flex-wrap: wrap; gap: 6px; margin-top: 10px;",
                            onclick: move |e| e.stop_propagation(),
                            for drv in drives_list() {
                                {
                                    let d_id = drv.id.clone();
                                    let d_path = drv.path.clone();
                                    let d_name = drv.name.clone();
                                    let d_total = drv.total_bytes.unwrap_or(0);
                                    let d_free = drv.free_bytes.unwrap_or(0).min(d_total);
                                    let is_active = active_drive_id() == d_id;
                                    let short_lbl = if !d_name.trim().is_empty() {
                                        d_name.clone()
                                    } else {
                                        friendly_storage_path(&d_path)
                                    };
                                    let d_is_android = d_id == "drive:internal"
                                        || d_path == "/storage/emulated/0"
                                        || d_path == "/sdcard";
                                    rsx! {
                                        button {
                                            r#type: "button",
                                            style: if is_active {
                                                "padding: 5px 11px; border-radius: 999px; border: 1px solid #38bdf8; background: rgba(56,189,248,0.18); color: #38bdf8; font-size: 0.78rem; font-weight: 600; cursor: pointer;"
                                            } else {
                                                "padding: 5px 11px; border-radius: 999px; border: 1px solid var(--border-strong); background: rgba(255,255,255,0.04); color: var(--text-muted); font-size: 0.78rem; font-weight: 500; cursor: pointer;"
                                            },
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                let adj_total = if d_is_android {
                                                    nominal_phone_total_bytes(d_total)
                                                } else {
                                                    d_total
                                                };
                                                active_drive_id.set(d_id.clone());
                                                storage_is_android.set(d_is_android);
                                                storage_total.set(adj_total);
                                                storage_free.set(d_free);
                                                storage_used.set(adj_total.saturating_sub(d_free));
                                                storage_root_label.set(short_lbl.clone());
                                            },
                                            "{short_lbl}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if all_files_needed() && document_count() == 0 {
                    div {
                        style: "display: flex; align-items: center; justify-content: space-between; gap: 10px; margin-top: 10px; padding: 10px 12px; border-radius: 10px; border: 1px solid rgba(59,130,246,0.32); background: rgba(59,130,246,0.1); font-size: 0.8rem;",
                        span { style: "color: var(--text-secondary);", "Allow All files access to show Documents (PDF/DOCX)" }
                        button {
                            r#type: "button",
                            style: "flex: 0 0 auto; padding: 6px 14px; border-radius: 8px; border: none; background: var(--primary); color: #fff; font-size: 0.78rem; font-weight: 600; cursor: pointer;",
                            onclick: move |e| {
                                e.stop_propagation();
                                spawn(async move {
                                    let _ = document::eval(
                                        "if (window.FastMojoNative && typeof window.FastMojoNative.postMessage === 'function') { window.FastMojoNative.postMessage(JSON.stringify({ type: 'request_all_files' })); }",
                                    );
                                });
                            },
                            "Enable"
                        }
                    }
                }
                if let Some(status_msg) = local_media_status() {
                    p {
                        style: "margin: 8px 2px 0; font-size: 0.78rem; color: #f59e0b; word-break: break-word;",
                        "{status_msg}"
                    }
                }

                div { class: "home-storage-tiles",
                    button {
                        class: "home-storage-tile",
                        r#type: "button",
                        onclick: move |_| {
                            handoff.pending.write().media_category = Some("image".to_string());
                            nav.push(Route::Media {});
                        },
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("photo") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Photos ({image_count()})" }
                            span { "{format_storage_bytes(image_bytes())}" }
                        }
                    }
                    button {
                        class: "home-storage-tile",
                        r#type: "button",
                        onclick: move |_| {
                            handoff.pending.write().media_category = Some("video".to_string());
                            nav.push(Route::Media {});
                        },
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("video") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Videos ({video_count()})" }
                            span { "{format_storage_bytes(video_bytes())}" }
                        }
                    }
                    button {
                        class: "home-storage-tile",
                        r#type: "button",
                        onclick: move |_| {
                            handoff.pending.write().fs_search_query = Some("type:document".to_string());
                            nav.push(Route::Files {});
                        },
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("document") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Documents ({document_count()})" }
                            span { "{format_storage_bytes(document_bytes())}" }
                        }
                    }
                    button {
                        class: "home-storage-tile",
                        r#type: "button",
                        onclick: move |_| {
                            handoff.pending.write().media_category = Some("audio".to_string());
                            nav.push(Route::Media {});
                        },
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("audio") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Audio ({audio_count()})" }
                            span { "{format_storage_bytes(audio_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Converted {},
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("converted") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Converted ({converted_count()})" }
                            span { "{format_storage_bytes(converted_bytes())}" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Vault {},
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("notes") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Notes ({note_total()})" }
                            span { "{note_total()} notes" }
                        }
                    }
                    Link { class: "home-storage-tile", to: Route::Trash {},
                        span { class: "home-storage-tile-icon is-iso",
                            { iso_storage_icon("trash") }
                        }
                        div { class: "home-storage-tile-meta",
                            strong { "Trash ({trash_count()})" }
                            span { "{format_storage_bytes(trash_bytes())}" }
                        }
                    }
                }
            }

            // 4-Column Quick Actions Grid
            section { class: "home-section",
                div { class: "home-section-head",
                    h2 { "Quick Actions" }
                }
                div { class: "quick-actions-grid",
                    Link { class: "quick-action-card", to: Route::Media {},
                        div { class: "qa-iso-icon",
                            { iso_qa_icon("media") }
                        }
                        strong { "Play Media" }
                        span { "{media_total()} local & server files" }
                    }
                    Link { class: "quick-action-card", to: Route::Convert {},
                        div { class: "qa-iso-icon",
                            { iso_qa_icon("convert") }
                        }
                        strong { "Convert & PDF" }
                        span { "Convert, scan, sign & OCR" }
                    }
                    Link { class: "quick-action-card", to: Route::Vault {},
                        div { class: "qa-iso-icon",
                            { iso_qa_icon("vault") }
                        }
                        strong { "Open Vault" }
                        span { "{note_total()} Markdown notes" }
                    }
                    Link {
                        class: "quick-action-card",
                        to: Route::Files {},
                        div { class: "qa-iso-icon",
                            { iso_qa_icon("files") }
                        }
                        strong { "File Manager" }
                        span { "Browse files, drives & transfer" }
                    }
                    Link { class: "quick-action-card", to: Route::Compress {},
                        div { class: "qa-iso-icon",
                            { iso_qa_icon("compress") }
                        }
                        strong { "Compress" }
                        span { "Shrink images & PDFs offline" }
                    }
                    Link { class: "quick-action-card", to: Route::Settings {},
                        div { class: "qa-iso-icon",
                            { iso_qa_icon("sync") }
                        }
                        strong { "Sync Server" }
                        span { "CasaOS, NAS & settings" }
                    }
                }
            }

            // Bottom Split: Recent Files + Instant Quick Convert
            div { class: "home-bottom-grid",
                // Recent Files
                section { class: "home-section",
                    div { class: "home-section-head",
                        h2 { "Recent Files" }
                        Link { class: "view-all-link", to: Route::Media {},
                            span { "View all" }
                            Icon { kind: IconKind::ChevronRight, size: 14 }
                        }
                    }

                    if recent_files.read().is_empty() {
                        div { class: "empty-panel",
                            Icon { kind: IconKind::File, size: 32 }
                            p { "No recent media or converted outputs yet. Upload media or convert a file to see activity here." }
                        }
                    } else {
                        div { class: "recent-files-list",
                            for entry in recent_files.read().iter() {
                                {
                                    let is_media = entry.kind == "media";
                                    let size_lbl = format_bytes(entry.size);
                                    let dl_url = api.convert_download_url(&entry.name);
                                    let view_url = if is_media {
                                        api.media_url(&entry.name)
                                    } else {
                                        dl_url.clone()
                                    };
                                    let pv_name = entry.name.clone();
                                    let pv_size = entry.size;
                                    let kind_lbl = if is_media { "Media Library" } else { "Converted Output" };
                                    rsx! {
                                        div {
                                            key: "{entry.kind}_{entry.name}",
                                            class: "recent-file-row",
                                            style: "cursor: pointer;",
                                            role: "button",
                                            tabindex: "0",
                                            onclick: move |_| {
                                                recent_preview.set(Some((pv_name.clone(), view_url.clone(), pv_size)));
                                            },
                                            span {
                                                class: if is_media { "recent-file-badge media" } else { "recent-file-badge" },
                                                "{entry.ext}"
                                            }
                                            div { class: "recent-file-meta",
                                                span { class: "recent-file-name", title: "{entry.name}", "{entry.name}" }
                                                span { class: "recent-file-sub", "{size_lbl} · {kind_lbl}" }
                                            }
                                            if is_media {
                                                Link {
                                                    class: "icon-button sm",
                                                    to: Route::Media {},
                                                    title: "Open in Media Library",
                                                    onclick: move |e: MouseEvent| e.stop_propagation(),
                                                    Icon { kind: IconKind::Play, size: 14 }
                                                }
                                            } else {
                                                a {
                                                    class: "icon-button sm",
                                                    href: "{dl_url}",
                                                    download: "{entry.name}",
                                                    title: "Download converted output",
                                                    onclick: move |e| e.stop_propagation(),
                                                    Icon { kind: IconKind::Download, size: 14 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Instant Quick Convert Card
                section { class: "home-quick-convert-card",
                    div { class: "quick-convert-header",
                        div {
                            h2 { "Quick File Convert" }
                            p { "Drop any document, image, or media for instant conversion." }
                        }
                        Link { class: "view-all-link", to: Route::Convert {},
                            span { "File Studio" }
                            Icon { kind: IconKind::ChevronRight, size: 14 }
                        }
                    }

                    if quick_file.read().is_none() {
                        div {
                            class: if quick_dragging() { "quick-dropzone active" } else { "quick-dropzone" },
                            ondragover: move |e| {
                                e.prevent_default();
                                quick_dragging.set(true);
                            },
                            ondragleave: move |_| quick_dragging.set(false),
                            ondrop: move |e| {
                                e.prevent_default();
                                quick_dragging.set(false);
                                if let Some(file) = e.files().into_iter().next() {
                                    let name = file.name();
                                    quick_name.set(name.clone());
                                    if let Some(target) = get_default_target(&name) {
                                        quick_target.set(Some(target.to_string()));
                                    }
                                    quick_file.set(Some(file));
                                    quick_result.set(None);
                                }
                            },
                            label { class: "quick-drop-label",
                                input {
                                    class: "sr-only",
                                    r#type: "file",
                                    accept: ".pdf,.docx,.doc,.pptx,.ppt,.txt,.md,.png,.jpg,.jpeg,.webp,.bmp,.tiff,.gif,.ico,.csv,.json,.mp4,.mkv,.mov,.avi,.webm,.mp3,.wav,.aac,.flac,.ogg,.m4a",
                                    onchange: move |e| {
                                        if let Some(file) = e.files().into_iter().next() {
                                            let name = file.name();
                                            quick_name.set(name.clone());
                                            if let Some(target) = get_default_target(&name) {
                                                quick_target.set(Some(target.to_string()));
                                            }
                                            quick_file.set(Some(file));
                                            quick_result.set(None);
                                        }
                                    },
                                }
                                div { class: "quick-drop-content",
                                    Icon { kind: IconKind::Download, size: 30 }
                                    div { class: "quick-drop-prompt",
                                        strong { "Drop a file or click to convert" }
                                        span { "PDF, DOCX, PNG, MP4, MKV, MP3, XLSX" }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "filee-home-card",
                            div { class: "filee-card-header",
                                div { class: "filee-source-info",
                                    span { class: "filee-format-badge",
                                        "{current_quick_name.rsplit('.').next().unwrap_or(\"\").to_uppercase()}"
                                    }
                                    div { class: "filee-name-group",
                                        strong { class: "filee-filename", "{current_quick_name}" }
                                        span { class: "filee-ready-hint", "Ready — pick output format" }
                                    }
                                }
                                button {
                                    class: "btn-ghost sm",
                                    onclick: move |_| {
                                        quick_file.set(None);
                                        quick_name.set(String::new());
                                        quick_target.set(None);
                                        quick_result.set(None);
                                    },
                                    "Clear"
                                }
                            }

                            div { class: "filee-target-section",
                                div { class: "target-label-row",
                                    strong { "Target Format" }
                                    if let Some(target) = quick_target.read().as_ref() {
                                        span { class: "active-target-hint", "{target.to_uppercase()}" }
                                    }
                                }

                                if available_targets.is_empty() {
                                    div { class: "target-empty-alert",
                                        "No conversion targets available for this file extension."
                                    }
                                } else {
                                    div { class: "filee-format-pills",
                                        for &target in &available_targets {
                                            {
                                                let target_str = target.to_string();
                                                let is_active = quick_target.read().as_deref() == Some(target);
                                                rsx! {
                                                    button {
                                                        key: "{target}",
                                                        class: if is_active { "filee-pill active" } else { "filee-pill" },
                                                        onclick: move |_| {
                                                            quick_target.set(Some(target_str.clone()));
                                                        },
                                                        span { class: "pill-name", "{target.to_uppercase()}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            div { class: "filee-action-row",
                                button {
                                    class: "btn-primary",
                                    disabled: quick_converting() || quick_target.read().is_none(),
                                    onclick: move |_| {
                                        let api = api.clone();
                                        let file = quick_file.read().clone();
                                        let target_fmt = quick_target.read().clone();
                                        if let Some(f) = file {
                                            quick_converting.set(true);
                                            quick_result.set(None);
                                            spawn(async move {
                                                let result = match f.read_bytes().await {
                                                    Ok(bytes) => api.convert_file_bytes(&f.name(), bytes.to_vec(), target_fmt).await,
                                                    Err(e) => Err(format!("Could not read file: {e}")),
                                                };
                                                quick_converting.set(false);
                                                match result {
                                                    Ok(resp) if resp.success => {
                                                        let name = resp.filename.unwrap_or_else(|| "document".to_string());
                                                        let dir = resp.direction.unwrap_or_else(|| "Converted".to_string());
                                                        quick_result.set(Some((name.clone(), dir)));
                                                        toast.success(format!("Converted: {name}"));
                                                        if let Ok(conv) = api.list_converted().await {
                                                            let mut refreshed: Vec<RecentEntry> = conv.files.into_iter().take(5).map(|cf| {
                                                                let ext = cf.filename.rsplit('.').next().unwrap_or("FILE").to_uppercase();
                                                                RecentEntry { name: cf.filename, kind: "converted", ext, size: cf.size }
                                                            }).collect();
                                                            refreshed.truncate(5);
                                                            recent_files.set(refreshed);
                                                        }
                                                    }
                                                    Ok(resp) => toast.error(resp.error.unwrap_or_else(|| "Conversion failed".to_string())),
                                                    Err(err) => toast.error(err),
                                                }
                                            });
                                        }
                                    },
                                    if quick_converting() {
                                        Icon { kind: IconKind::Refresh, size: 16 }
                                        span { "Converting…" }
                                    } else if let Some(target) = quick_target.read().as_ref() {
                                        Icon { kind: IconKind::Convert, size: 16 }
                                        span { "Convert to {target.to_uppercase()}" }
                                    } else {
                                        Icon { kind: IconKind::Convert, size: 16 }
                                        span { "Select Target" }
                                    }
                                }
                            }

                            if let Some((filename, direction)) = quick_result.read().clone() {
                                {
                                    let dl_url = api.convert_download_url(&filename);
                                    rsx! {
                                        div { class: "alert-banner success",
                                            Icon { kind: IconKind::Check, size: 18 }
                                            div { class: "alert-content",
                                                strong { "{direction}" }
                                                p { "{filename}" }
                                            }
                                            a {
                                                class: "btn-primary sm",
                                                href: "{dl_url}",
                                                download: "{filename}",
                                                Icon { kind: IconKind::Download, size: 14 }
                                                span { "Download" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if drives_modal_open() {
                div {
                    class: "modal-backdrop",
                    style: "z-index: 2400;",
                    onclick: move |_| drives_modal_open.set(false),
                    div {
                        class: "drives-modal-card",
                        onclick: move |e| e.stop_propagation(),
                        div { class: "drives-modal-head",
                            h3 { "Drives & Storage" }
                            button {
                                class: "icon-button sm",
                                r#type: "button",
                                aria_label: "Close",
                                onclick: move |_| drives_modal_open.set(false),
                                Icon { kind: IconKind::Close, size: 16 }
                            }
                        }
                        if drives_loading() {
                            p { class: "drives-modal-empty", "Scanning storage…" }
                        } else if drives_list.read().is_empty() {
                            p { class: "drives-modal-empty", "No drives detected." }
                        } else {
                            div { class: "drives-modal-list",
                                for drv in drives_list.read().iter() {
                                    {
                                        let total = drv.total_bytes.unwrap_or(0);
                                        let free = drv.free_bytes.unwrap_or(0);
                                        let used = total.saturating_sub(free);
                                        let pct = if total > 0 {
                                            ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
                                        } else {
                                            0.0
                                        };
                                        let icon = if drv.kind == "nas" {
                                            IconKind::Server
                                        } else {
                                            IconKind::Folder
                                        };
                                        rsx! {
                                            button {
                                                key: "hdrv-{drv.id}",
                                                class: "drives-modal-item",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    drives_modal_open.set(false);
                                                    nav.push(Route::Files {});
                                                },
                                                div { class: "drives-modal-row-top",
                                                    span { class: "drives-modal-icon",
                                                        Icon { kind: icon, size: 18 }
                                                    }
                                                    div { class: "drives-modal-meta",
                                                        strong { "{drv.name}" }
                                                        span { "{drv.path}" }
                                                    }
                                                    if total > 0 {
                                                        span { class: "drives-modal-pct", "{pct:.0}%" }
                                                    }
                                                }
                                                if total > 0 {
                                                    div { class: "home-storage-bar",
                                                        div { class: "home-storage-bar-fill", style: "width: {pct:.1}%;" }
                                                    }
                                                    div { class: "drives-modal-sub",
                                                        span { "{format_disk_bytes(used)} used of {format_disk_bytes(total)}" }
                                                        span { "{format_disk_bytes(free)} free" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if !largest_loading() && !largest_files.read().is_empty() {
                            div { style: "margin-top: 8px; padding-top: 12px; border-top: 1px solid var(--border-subtle); display: flex; flex-direction: column; gap: 8px;",
                                div { style: "display: flex; align-items: center; justify-content: space-between;",
                                    strong { style: "font-size: 0.86rem; color: var(--text-primary);", "Largest Files (Storage Analyzer)" }
                                    span { style: "font-size: 0.72rem; color: var(--text-muted);", "Top {largest_files.read().len()}" }
                                }
                                div { style: "display: flex; flex-direction: column; gap: 6px; max-height: 220px; overflow-y: auto;",
                                    for lf in largest_files.read().iter() {
                                        {
                                            let lf_name = lf.name.clone();
                                            let lf_path = lf.path.clone();
                                            let lf_size = format_storage_bytes(lf.size);
                                            rsx! {
                                                button {
                                                    key: "lhog-{lf.path}",
                                                    class: "drives-modal-item",
                                                    r#type: "button",
                                                    style: "padding: 8px 10px;",
                                                    onclick: move |_| {
                                                        handoff.pending.write().fs_search_query = Some(lf_name.clone());
                                                        drives_modal_open.set(false);
                                                        nav.push(Route::Files {});
                                                    },
                                                    div { style: "display: flex; align-items: center; justify-content: space-between; gap: 8px; width: 100%;",
                                                        div { style: "min-width: 0; text-align: left;",
                                                            strong { style: "display: block; font-size: 0.82rem; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;", "{lf.name}" }
                                                            span { style: "display: block; font-size: 0.7rem; color: var(--text-muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis;", "{lf_path}" }
                                                        }
                                                        span { style: "flex-shrink: 0; font-size: 0.76rem; font-weight: 700; color: var(--primary); font-variant-numeric: tabular-nums;", "{lf_size}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if largest_loading() {
                            p { class: "drives-modal-empty", "Analyzing largest files…" }
                        }
                    }
                }
            }

            if let Some((pv_name, pv_url, pv_size)) = recent_preview() {
                {
                    let ext = pv_name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                    let is_img = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "avif" | "heic");
                    let is_vid = matches!(ext.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi" | "m4v");
                    let is_aud = matches!(ext.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus");
                    let is_pdf = ext == "pdf";
                    let pv_sz = format_bytes(pv_size);
                    rsx! {
                        div {
                            class: "modal-backdrop gdoc-backdrop is-fullscreen",
                            role: "dialog",
                            aria_modal: "true",
                            onclick: move |_| recent_preview.set(None),
                            div {
                                class: "gdoc-shell is-fullscreen",
                                onclick: move |e| e.stop_propagation(),
                                div { class: "gdoc-topbar",
                                    button {
                                        class: "gdoc-icon-btn",
                                        r#type: "button",
                                        aria_label: "Close preview",
                                        onclick: move |_| recent_preview.set(None),
                                        Icon { kind: IconKind::ChevronLeft, size: 22 }
                                    }
                                    div { class: "gdoc-title-wrap",
                                        div { class: "gdoc-title", "{pv_name}" }
                                        div { class: "gdoc-subtitle", "{pv_sz}" }
                                    }
                                    a {
                                        class: "gdoc-icon-btn",
                                        href: "{pv_url}",
                                        download: "{pv_name}",
                                        title: "Download",
                                        Icon { kind: IconKind::Download, size: 20 }
                                    }
                                }
                                div { class: "gdoc-body",
                                    if is_img {
                                        div { class: "fs-quicklook-media is-full-photo",
                                            img { class: "fs-quicklook-image", src: "{pv_url}", alt: "{pv_name}" }
                                        }
                                    } else if is_vid {
                                        div { class: "fs-quicklook-media is-full-photo",
                                            video { class: "fs-quicklook-video", src: "{pv_url}", controls: true, autoplay: true, playsinline: true, style: "max-width:100%;max-height:100%;" }
                                        }
                                    } else if is_aud {
                                        div { class: "fs-quicklook-media is-full-photo", style: "flex-direction:column;gap:18px;padding:24px;",
                                            Icon { kind: IconKind::Music, size: 48 }
                                            p { style: "color:#f1f5f9;font-weight:600;text-align:center;word-break:break-word;", "{pv_name}" }
                                            audio { src: "{pv_url}", controls: true, autoplay: true, style: "width:min(360px,92%);" }
                                        }
                                    } else if is_pdf {
                                        div { class: "fs-quicklook-media is-full-photo", style: "width:100%;height:100%;padding:0;",
                                            iframe {
                                                src: "{pv_url}",
                                                title: "{pv_name}",
                                                style: "width:100%;height:100%;border:none;background:#fff;",
                                            }
                                        }
                                    } else {
                                        div { class: "fs-quicklook-media is-full-photo", style: "flex-direction:column;gap:14px;padding:24px;",
                                            Icon { kind: IconKind::File, size: 48 }
                                            p { style: "color:#e2e8f0;font-weight:600;text-align:center;word-break:break-word;", "{pv_name}" }
                                            a {
                                                class: "btn-primary",
                                                href: "{pv_url}",
                                                download: "{pv_name}",
                                                Icon { kind: IconKind::Download, size: 16 }
                                                span { "Download / Open" }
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

fn count_notes(items: &[crate::api::VaultItem]) -> usize {
    items.iter().fold(0, |acc, item| {
        let self_count = usize::from(item.item_type == "file");
        let child_count = item.children.as_deref().map(count_notes).unwrap_or(0);
        acc + self_count + child_count
    })
}
