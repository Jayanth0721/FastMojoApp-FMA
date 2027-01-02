//! Minimal Solar Icons (Linear Style) - CC BY 4.0 (480 Design / solar-icons.dev)
//! Free for personal and commercial use with attribution.
//! Clean 1.5px stroke, geometric curves, non-overshowing minimal aesthetic.

use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub enum IconKind {
    Home,
    Media,
    Convert,
    Vault,
    Settings,
    Sun,
    Moon,
    Upload,
    Download,
    Trash,
    Edit,
    Folder,
    File,
    Search,
    Play,
    Music,
    Image,
    Grid,
    List,
    Check,
    Alert,
    Close,
    Plus,
    Refresh,
    Graph,
    Link,
    ZoomIn,
    ZoomOut,
    Rotate,
    ChevronLeft,
    ChevronRight,
    Save,
    Menu,
    ArrowUpRight,
    Eye,
    Split,
    Lock,
    Unlock,
    Volume,
    VolumeMute,
    Subtitles,
    Camera,
    Sliders,
    Rewind10,
    Forward10,
    Pause,
    Maximize,
    Minimize,
    AspectRatio,
    FlipHorizontal,
    Repeat,
    Keyboard,
    InfoCircle,
    Speedometer,
    Server,
    Cloud,
    Compress,
    Shuffle,
    Playlist,
    Grip,
    ArrowUp,
    ArrowDown,
    Video,
    Archive,
    Layers,
    Share,
    SkipBack,
    SkipForward,
    Cast,
    Scissors,
    Headphones,
    MoreVertical,
    ChevronDown,
    ChevronUp,
    Minus,
    Jobs,
    Undo,
    Redo,
}

#[component]
pub fn Icon(
    kind: IconKind,
    #[props(default = 18)] size: u32,
    #[props(default = String::new())] class: String,
) -> Element {
    let svg_class = if class.is_empty() {
        "ui-icon".to_string()
    } else {
        format!("ui-icon {class}")
    };

    rsx! {
        svg {
            class: "{svg_class}",
            width: "{size}",
            height: "{size}",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.75",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            "aria-hidden": "true",
            match kind {
                IconKind::Home => rsx! {
                    path { d: "M22 12.2c0-2.28 0-3.42-.52-4.37-.52-.95-1.47-1.54-3.37-2.72l-2-1.24C14.1 2.62 13.1 2 12 2s-2.1.62-4.11 1.87l-2 1.24c-1.9 1.18-2.85 1.77-3.37 2.72C2 8.78 2 9.92 2 12.2v1.53c0 3.9 0 5.85 1.17 7.06C4.34 22 6.23 22 10 22h4c3.77 0 5.66 0 6.83-1.21C22 19.58 22 17.63 22 13.73v-1.53Z" }
                    path { d: "M15 18H9" }
                },
                IconKind::Media => rsx! {
                    rect { x: "2.5", y: "4", width: "19", height: "16", rx: "3.5" }
                    path { d: "m10 9 5 3-5 3V9Z" }
                },
                IconKind::Convert => rsx! {
                    path { d: "M4 12a8 8 0 0 1 14.57-4.53V4m0 3.47H15" }
                    path { d: "M20 12a8 8 0 0 1-14.57 4.53V20m0-3.47H9" }
                },
                IconKind::Vault => rsx! {
                    rect { x: "2.5", y: "3.5", width: "19", height: "17", rx: "4" }
                    circle { cx: "12", cy: "12", r: "3.5" }
                    path { d: "M12 10v4" }
                    path { d: "M10 12h4" }
                },
                IconKind::Settings => rsx! {
                    circle { cx: "12", cy: "12", r: "3" }
                    path { d: "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" }
                },
                IconKind::Sun => rsx! {
                    circle { cx: "12", cy: "12", r: "4" }
                    path { d: "M12 2v2m0 16v2M4 12H2m20 0h-2m-.93-7.07-1.41 1.41M6.34 17.66l-1.41 1.41m14.14 0-1.41-1.41M6.34 6.34 4.93 4.93" }
                },
                IconKind::Moon => rsx! {
                    path { d: "M21.53 15.93c-.75.1-1.51.15-2.29.15-6.21 0-11.24-5.03-11.24-11.24 0-.78.05-1.54.15-2.29C4.7 3.95 2.25 7.37 2.25 11.38 2.25 16.74 6.6 21.09 11.96 21.09c4.01 0 7.43-2.45 8.83-5.9.25.24.49.49.74.74Z" }
                },
                IconKind::Upload => rsx! {
                    path { d: "M12 15V3m0 0L8 7m4-4 4 4" }
                    path { d: "M2 17c0 2.21 1.79 4 4 4h12c2.21 0 4-1.79 4-4" }
                },
                IconKind::Download => rsx! {
                    path { d: "M12 3v12m0 0 4-4m-4 4-4-4" }
                    path { d: "M2 17c0 2.21 1.79 4 4 4h12c2.21 0 4-1.79 4-4" }
                },
                IconKind::Trash => rsx! {
                    path { d: "M4 6h16" }
                    path { d: "M10 11v6m4-6v6" }
                    path { d: "m6 6 .88 12.33C6.96 19.27 7.74 20 8.68 20h6.64c.94 0 1.72-.73 1.8-1.67L18 6" }
                    path { d: "M9 6V4c0-.55.45-1 1-1h4c.55 0 1 .45 1 1v2" }
                },
                IconKind::Edit => rsx! {
                    path { d: "M11 4H4a1 1 0 0 0-1 1v15a1 1 0 0 0 1 1h15a1 1 0 0 0 1-1v-7" }
                    path { d: "m18.5 2.5 3 3L12 15l-4 1 1-4 9.5-9.5Z" }
                },
                IconKind::Folder => rsx! {
                    path { d: "M2 7c0-1.66 1.34-3 3-3h3.5c.9 0 1.75.4 2.32 1.09l.88 1.07c.4.48.97.76 1.59.76H19c1.66 0 3 1.34 3 3V17c0 1.66-1.34 3-3 3H5c-1.66 0-3-1.34-3-3V7Z" }
                },
                IconKind::File => rsx! {
                    path { d: "M3 7c0-1.66 1.34-3 3-3h7.5L19 9.5V17c0 1.66-1.34 3-3 3H6c-1.66 0-3-1.34-3-3V7Z" }
                    path { d: "M13 4v4.5a1.5 1.5 0 0 0 1.5 1.5H19" }
                    path { d: "M7 13h8m-8 3h5" }
                },
                IconKind::Search => rsx! {
                    circle { cx: "11.5", cy: "11.5", r: "7" }
                    path { d: "m16.5 16.5 4.5 4.5" }
                },
                IconKind::Play => rsx! {
                    path {
                        d: "M7 5.2v13.6a1 1 0 0 0 1.52.85l10.8-6.8a1 1 0 0 0 0-1.7L8.52 4.35A1 1 0 0 0 7 5.2Z",
                        fill: "currentColor",
                        stroke: "none",
                    }
                },
                IconKind::Music => rsx! {
                    circle { cx: "6", cy: "18", r: "3" }
                    circle { cx: "18", cy: "16", r: "3" }
                    path { d: "M9 18V5l12-2v13" }
                    path { d: "m9 9 12-2" }
                },
                IconKind::Image => rsx! {
                    rect { x: "2.5", y: "3.5", width: "19", height: "17", rx: "4" }
                    circle { cx: "8.5", cy: "8.5", r: "1.5" }
                    path { d: "m2.5 16 4.5-5 7 7m-1-3 3-3 5.5 5.5" }
                },
                IconKind::Grid => rsx! {
                    rect { x: "2.5", y: "2.5", width: "8", height: "8", rx: "2" }
                    rect { x: "13.5", y: "2.5", width: "8", height: "8", rx: "2" }
                    rect { x: "2.5", y: "13.5", width: "8", height: "8", rx: "2" }
                    rect { x: "13.5", y: "13.5", width: "8", height: "8", rx: "2" }
                },
                IconKind::List => rsx! {
                    path { d: "M9 6h11M9 12h11M9 18h11" }
                    circle { cx: "4.5", cy: "6", r: "1" }
                    circle { cx: "4.5", cy: "12", r: "1" }
                    circle { cx: "4.5", cy: "18", r: "1" }
                },
                IconKind::Check => rsx! {
                    circle { cx: "12", cy: "12", r: "9" }
                    path { d: "m8.5 12.5 2.5 2.5 4.5-5" }
                },
                IconKind::Alert => rsx! {
                    circle { cx: "12", cy: "12", r: "9" }
                    path { d: "M12 7v6m0 3.5v.5" }
                },
                IconKind::Close => rsx! {
                    path { d: "m17 7-10 10m0-10 10 10" }
                },
                IconKind::Plus => rsx! {
                    path { d: "M12 4v16m-8-8h16" }
                },
                IconKind::Refresh => rsx! {
                    path { d: "M19.72 14.5a8 8 0 1 1-1.08-6.94" }
                    path { d: "M19 3v5h-5" }
                },
                IconKind::Graph => rsx! {
                    circle { cx: "5", cy: "6", r: "2.5" }
                    circle { cx: "19", cy: "6", r: "2.5" }
                    circle { cx: "12", cy: "18", r: "2.5" }
                    path { d: "M7.5 7h9M6.5 8.5 10.5 16m7-7.5L13.5 16" }
                },
                IconKind::Link => rsx! {
                    path { d: "M9 13.5a3 3 0 0 0 4.24 0l3-3a3 3 0 0 0-4.24-4.24L10.5 7.5" }
                    path { d: "M15 10.5a3 3 0 0 0-4.24 0l-3 3a3 3 0 0 0 4.24 4.24l1.5-1.5" }
                },
                IconKind::ZoomIn => rsx! {
                    circle { cx: "11.5", cy: "11.5", r: "7" }
                    path { d: "m16.5 16.5 4.5 4.5M9 11.5h5M11.5 9v5" }
                },
                IconKind::ZoomOut => rsx! {
                    circle { cx: "11.5", cy: "11.5", r: "7" }
                    path { d: "m16.5 16.5 4.5 4.5M9 11.5h5" }
                },
                IconKind::Rotate => rsx! {
                    path { d: "M19.72 14.5a8 8 0 1 1-1.08-6.94" }
                    path { d: "M19 3v5h-5" }
                },
                IconKind::ChevronLeft => rsx! {
                    path { d: "m15 19-7-7 7-7" }
                },
                IconKind::ChevronRight => rsx! {
                    path { d: "m9 5 7 7-7 7" }
                },
                IconKind::Save => rsx! {
                    path { d: "M3 7c0-1.66 1.34-3 3-3h9.5L19 7.5V17c0 1.66-1.34 3-3 3H6c-1.66 0-3-1.34-3-3V7Z" }
                    path { d: "M8 4v4h6V4M7 20v-6h8v6" }
                },
                IconKind::Menu => rsx! {
                    path { d: "M4 6h16M4 12h16M4 18h16" }
                },
                IconKind::ArrowUpRight => rsx! {
                    path { d: "m6 18 12-12m0 0H10m8 0v8" }
                },
                IconKind::Eye => rsx! {
                    path { d: "M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z" }
                    circle { cx: "12", cy: "12", r: "3" }
                },
                IconKind::Split => rsx! {
                    rect { x: "3", y: "4", width: "18", height: "16", rx: "3" }
                    path { d: "M12 4v16" }
                },
                IconKind::Lock => rsx! {
                    rect { x: "3.5", y: "10", width: "17", height: "11", rx: "3" }
                    path { d: "M7 10V7a5 5 0 0 1 10 0v3" }
                    circle { cx: "12", cy: "15", r: "1.25" }
                    path { d: "M12 16.25V18" }
                },
                IconKind::Unlock => rsx! {
                    rect { x: "3.5", y: "10", width: "17", height: "11", rx: "3" }
                    path { d: "M7 10V7a5 5 0 0 1 10 0" }
                    circle { cx: "12", cy: "15", r: "1.25" }
                    path { d: "M12 16.25V18" }
                },
                IconKind::Volume => rsx! {
                    path { d: "M3 13.5v-3a2 2 0 0 1 2-2h2.5L12 4.5v15l-4.5-4H5a2 2 0 0 1-2-2Z" }
                    path { d: "M15.5 8.5a5 5 0 0 1 0 7" }
                    path { d: "M18.5 6a8.5 8.5 0 0 1 0 12" }
                },
                IconKind::VolumeMute => rsx! {
                    path { d: "M3 13.5v-3a2 2 0 0 1 2-2h2.5L12 4.5v15l-4.5-4H5a2 2 0 0 1-2-2Z" }
                    path { d: "m16 9 5 5m0-5-5 5" }
                },
                IconKind::Subtitles => rsx! {
                    rect { x: "2.5", y: "4", width: "19", height: "16", rx: "3.5" }
                    path { d: "M6.5 10.5h4m3 0h4m-11 3.5h8.5" }
                },
                IconKind::Camera => rsx! {
                    rect { x: "2.5", y: "6.5", width: "19", height: "14", rx: "3.5" }
                    circle { cx: "12", cy: "13.5", r: "3" }
                    path { d: "m8.5 6.5 1-2.5h5l1 2.5" }
                },
                IconKind::Sliders => rsx! {
                    path { d: "M4 21v-7m0-4V3m8 18v-9m0-4V3m8 18v-5m0-4V3" }
                    circle { cx: "4", cy: "12", r: "2" }
                    circle { cx: "12", cy: "10", r: "2" }
                    circle { cx: "20", cy: "14", r: "2" }
                },
                IconKind::Rewind10 => rsx! {
                    path { d: "M3 12a9 9 0 1 0 3-6.7L3 8" }
                    path { d: "M3 3v5h5" }
                    text {
                        x: "12",
                        y: "15.2",
                        font_size: "7.8",
                        font_weight: "700",
                        text_anchor: "middle",
                        fill: "currentColor",
                        stroke: "none",
                        "10"
                    }
                },
                IconKind::Forward10 => rsx! {
                    path { d: "M21 12a9 9 0 1 1-3-6.7L21 8" }
                    path { d: "M21 3v5h-5" }
                    text {
                        x: "12",
                        y: "15.2",
                        font_size: "7.8",
                        font_weight: "700",
                        text_anchor: "middle",
                        fill: "currentColor",
                        stroke: "none",
                        "10"
                    }
                },
                IconKind::Pause => rsx! {
                    rect { x: "6", y: "4.5", width: "4.2", height: "15", rx: "1.2", fill: "currentColor", stroke: "none" }
                    rect { x: "13.8", y: "4.5", width: "4.2", height: "15", rx: "1.2", fill: "currentColor", stroke: "none" }
                },
                IconKind::Maximize => rsx! {
                    path { d: "M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4" }
                },
                IconKind::Minimize => rsx! {
                    path { d: "M9 4v4a1 1 0 0 1-1 1H4M20 9h-4a1 1 0 0 1-1-1V4M15 20v-4a1 1 0 0 1 1-1h4M4 15h4a1 1 0 0 1 1 1v4" }
                },
                IconKind::AspectRatio => rsx! {
                    rect { x: "2.5", y: "4.5", width: "19", height: "15", rx: "3.5" }
                    path { d: "M7 8h3m4 0h3M7 16h3m4 0h3" }
                },
                IconKind::FlipHorizontal => rsx! {
                    path { d: "M12 3v18" }
                    path { d: "m16 7 5 5-5 5V7ZM8 7 3 12l5 5V7Z" }
                },
                IconKind::Repeat => rsx! {
                    path { d: "m17 2 4 4-4 4" }
                    path { d: "M3 11V9a4 4 0 0 1 4-4h14" }
                    path { d: "m7 22-4-4 4-4" }
                    path { d: "M21 13v2a4 4 0 0 1-4 4H3" }
                },
                IconKind::Keyboard => rsx! {
                    rect { x: "2.5", y: "4.5", width: "19", height: "15", rx: "3.5" }
                    path { d: "M7 9h.01M10.3 9h.01M13.7 9h.01M17 9h.01M7 12h.01M10.3 12h.01M13.7 12h.01M17 12h.01M8.5 15.5h7" }
                },
                IconKind::InfoCircle => rsx! {
                    circle { cx: "12", cy: "12", r: "9" }
                    path { d: "M12 8h.01" }
                    path { d: "M12 11.5v4.5" }
                },
                IconKind::Speedometer => rsx! {
                    path { d: "M4.93 19.07A10 10 0 1 1 19.07 19.07" }
                    circle { cx: "12", cy: "13", r: "1.5" }
                    path { d: "m13 12 3.5-3.5" }
                },
                IconKind::Server => rsx! {
                    rect { x: "3", y: "4", width: "18", height: "6", rx: "2" }
                    rect { x: "3", y: "14", width: "18", height: "6", rx: "2" }
                    path { d: "M7 7h.01M7 17h.01M17 7h.01M17 17h.01" }
                },
                IconKind::Cloud => rsx! {
                    path { d: "M6.5 19a4.5 4.5 0 0 1-.82-8.92A7 7 0 0 1 19.36 12 4.5 4.5 0 0 1 17.5 20H6.5Z" }
                },
                IconKind::Compress => rsx! {
                    path { d: "M7 7L17 17m0 0L7 17M17 7L7 17M7 7L17 7" }
                    path { d: "M10 7h4m0 0v4m0-4L6 11" }
                    path { d: "M14 17h-4m0 0v-4m0 4l4-4" }
                },
                IconKind::Shuffle => rsx! {
                    path { d: "M16 3h5v5m0 8v5h-5M4 20l5.5-5.5m5-5L21 3M4 4l17 17" }
                },
                IconKind::Playlist => rsx! {
                    path { d: "M3 6h13M3 12h13M3 18h8m8-7v8l6-4-6-4Z" }
                },
                IconKind::Grip => rsx! {
                    circle { cx: "9", cy: "6", r: "1.25" }
                    circle { cx: "9", cy: "12", r: "1.25" }
                    circle { cx: "9", cy: "18", r: "1.25" }
                    circle { cx: "15", cy: "6", r: "1.25" }
                    circle { cx: "15", cy: "12", r: "1.25" }
                    circle { cx: "15", cy: "18", r: "1.25" }
                },
                IconKind::ArrowUp => rsx! {
                    path { d: "M12 19V5m-6 6 6-6 6 6" }
                },
                IconKind::ArrowDown => rsx! {
                    path { d: "M12 5v14m-6-6 6 6 6-6" }
                },
                IconKind::Video => rsx! {
                    rect { x: "2.5", y: "5.5", width: "13.5", height: "13", rx: "3" }
                    path { d: "m16 9.5 5.5-3.5v12L16 14.5v-5Z" }
                },
                IconKind::Archive => rsx! {
                    rect { x: "3", y: "4", width: "18", height: "4", rx: "1.5" }
                    path { d: "M4 8v10a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4" }
                },
                IconKind::Layers => rsx! {
                    path { d: "m12 2 9 4.5-9 4.5-9-4.5L12 2ZM3 11.5l9 4.5 9-4.5M3 16.5l9 4.5 9-4.5" }
                },
                IconKind::Share => rsx! {
                    path { d: "M15 3h6v6" }
                    path { d: "M10 14 21 3" }
                    path { d: "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" }
                },
                IconKind::SkipBack => rsx! {
                    rect { x: "5", y: "5", width: "2.4", height: "14", rx: "0.8", fill: "currentColor", stroke: "none" }
                    path { d: "M19 5.5v13a.8.8 0 0 1-1.26.65l-9.1-6.5a.8.8 0 0 1 0-1.3l9.1-6.5A.8.8 0 0 1 19 5.5Z", fill: "currentColor", stroke: "none" }
                },
                IconKind::SkipForward => rsx! {
                    path { d: "M5 5.5v13a.8.8 0 0 0 1.26.65l9.1-6.5a.8.8 0 0 0 0-1.3l-9.1-6.5A.8.8 0 0 0 5 5.5Z", fill: "currentColor", stroke: "none" }
                    rect { x: "16.6", y: "5", width: "2.4", height: "14", rx: "0.8", fill: "currentColor", stroke: "none" }
                },
                IconKind::Cast => rsx! {
                    path { d: "M2 16.1A5 5 0 0 1 5.9 20" }
                    path { d: "M2 12.05A9 9 0 0 1 9.95 20" }
                    path { d: "M2 8V6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-6" }
                    circle { cx: "2.5", cy: "19.5", r: "1", fill: "currentColor", stroke: "none" }
                },
                IconKind::Scissors => rsx! {
                    circle { cx: "6", cy: "6", r: "3" }
                    circle { cx: "6", cy: "18", r: "3" }
                    path { d: "M20 4 8.12 15.88M14.47 14.48 20 20M8.12 8.12 12 12" }
                },
                IconKind::Headphones => rsx! {
                    path { d: "M3 14v-2a9 9 0 0 1 18 0v2" }
                    rect { x: "3", y: "14", width: "4", height: "6", rx: "1.5" }
                    rect { x: "17", y: "14", width: "4", height: "6", rx: "1.5" }
                },
                IconKind::MoreVertical => rsx! {
                    circle { cx: "12", cy: "5", r: "1.6", fill: "currentColor", stroke: "none" }
                    circle { cx: "12", cy: "12", r: "1.6", fill: "currentColor", stroke: "none" }
                    circle { cx: "12", cy: "19", r: "1.6", fill: "currentColor", stroke: "none" }
                },
                IconKind::ChevronDown => rsx! {
                    path { d: "m6 9 6 6 6-6" }
                },
                IconKind::ChevronUp => rsx! {
                    path { d: "m18 15-6-6-6 6" }
                },
                IconKind::Minus => rsx! {
                    path { d: "M5 12h14" }
                },
                // Calendar + clock silhouette for background Jobs queue
                IconKind::Jobs => rsx! {
                    path { d: "M21 12.5V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h7" }
                    line { x1: "16", y1: "2", x2: "16", y2: "6" }
                    line { x1: "8", y1: "2", x2: "8", y2: "6" }
                    line { x1: "3", y1: "10", x2: "21", y2: "10" }
                    circle { cx: "18", cy: "18", r: "4" }
                    path { d: "M18 16.3v1.9l1.2.8" }
                },
                // Curved Undo / Redo arrows
                IconKind::Undo => rsx! {
                    path { d: "M9 14L4 9l5-5" }
                    path { d: "M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5v0a5.5 5.5 0 0 1-5.5 5.5H11" }
                },
                IconKind::Redo => rsx! {
                    path { d: "M15 14l5-5-5-5" }
                    path { d: "M20 9H9.5A5.5 5.5 0 0 0 4 14.5v0A5.5 5.5 0 0 0 9.5 20H13" }
                },
            }
        }
    }
}
