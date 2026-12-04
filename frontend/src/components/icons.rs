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
    Shuffle,
    Playlist,
    Grip,
    ArrowUp,
    ArrowDown,
    Video,
    Archive,
    Layers,
    Share,
}

fn isometric_asset(kind: IconKind) -> Option<Asset> {
    match kind {
        IconKind::Home => Some(asset!("/assets/icons/home.png")),
        IconKind::Media => Some(asset!("/assets/icons/media.png")),
        IconKind::Convert => Some(asset!("/assets/icons/convert.png")),
        IconKind::Vault => Some(asset!("/assets/icons/vault.png")),
        IconKind::Settings => Some(asset!("/assets/icons/settings.png")),
        IconKind::Sun => Some(asset!("/assets/icons/sun.png")),
        IconKind::Moon => Some(asset!("/assets/icons/moon.png")),
        IconKind::Upload => Some(asset!("/assets/icons/upload.png")),
        IconKind::Download => Some(asset!("/assets/icons/download.png")),
        IconKind::Trash => Some(asset!("/assets/icons/trash.png")),
        IconKind::Edit => Some(asset!("/assets/icons/edit.png")),
        IconKind::Folder => Some(asset!("/assets/icons/folder.png")),
        IconKind::File => Some(asset!("/assets/icons/file.png")),
        IconKind::Search => Some(asset!("/assets/icons/search.png")),
        IconKind::Play => Some(asset!("/assets/icons/play.png")),
        IconKind::Music => Some(asset!("/assets/icons/music.png")),
        IconKind::Image => Some(asset!("/assets/icons/image.png")),
        IconKind::Grid => Some(asset!("/assets/icons/grid.png")),
        IconKind::List => Some(asset!("/assets/icons/list.png")),
        IconKind::Check => Some(asset!("/assets/icons/check.png")),
        IconKind::Alert => Some(asset!("/assets/icons/alert.png")),
        IconKind::Close => Some(asset!("/assets/icons/close.png")),
        IconKind::Plus => Some(asset!("/assets/icons/plus.png")),
        IconKind::Refresh => Some(asset!("/assets/icons/refresh.png")),
        IconKind::Graph => Some(asset!("/assets/icons/graph.png")),
        IconKind::Link => Some(asset!("/assets/icons/link.png")),
        IconKind::ZoomIn => Some(asset!("/assets/icons/zoom_in.png")),
        IconKind::ZoomOut => Some(asset!("/assets/icons/zoom_out.png")),
        IconKind::Rotate => Some(asset!("/assets/icons/rotate.png")),
        IconKind::ChevronLeft => Some(asset!("/assets/icons/chevron_left.png")),
        IconKind::ChevronRight => Some(asset!("/assets/icons/chevron_right.png")),
        IconKind::Save => Some(asset!("/assets/icons/save.png")),
        IconKind::Menu => Some(asset!("/assets/icons/menu.png")),
        IconKind::ArrowUpRight => Some(asset!("/assets/icons/arrow_up_right.png")),
        IconKind::Eye => Some(asset!("/assets/icons/eye.png")),
        IconKind::Split => Some(asset!("/assets/icons/split.png")),
        IconKind::Lock => Some(asset!("/assets/icons/lock.png")),
        IconKind::Unlock => Some(asset!("/assets/icons/unlock.png")),
        IconKind::Volume => Some(asset!("/assets/icons/volume.png")),
        IconKind::VolumeMute => Some(asset!("/assets/icons/volume_mute.png")),
        IconKind::Subtitles => Some(asset!("/assets/icons/subtitles.png")),
        IconKind::Camera => Some(asset!("/assets/icons/camera.png")),
        IconKind::Sliders => Some(asset!("/assets/icons/sliders.png")),
        IconKind::Pause => Some(asset!("/assets/icons/pause.png")),
        IconKind::Maximize => Some(asset!("/assets/icons/maximize.png")),
        IconKind::Minimize => Some(asset!("/assets/icons/minimize.png")),
        IconKind::AspectRatio => Some(asset!("/assets/icons/aspect_ratio.png")),
        IconKind::FlipHorizontal => Some(asset!("/assets/icons/flip_horizontal.png")),
        IconKind::Repeat => Some(asset!("/assets/icons/repeat.png")),
        IconKind::Keyboard => Some(asset!("/assets/icons/keyboard.png")),
        IconKind::InfoCircle => Some(asset!("/assets/icons/info_circle.png")),
        IconKind::Speedometer => Some(asset!("/assets/icons/speedometer.png")),
        IconKind::Server => Some(asset!("/assets/icons/server.png")),
        IconKind::Cloud => Some(asset!("/assets/icons/server.png")),
        IconKind::Shuffle => Some(asset!("/assets/icons/shuffle.png")),
        IconKind::Playlist => Some(asset!("/assets/icons/playlist.png")),
        IconKind::Grip => Some(asset!("/assets/icons/grip.png")),
        IconKind::ArrowUp => Some(asset!("/assets/icons/arrow_up.png")),
        IconKind::ArrowDown => Some(asset!("/assets/icons/arrow_down.png")),
        IconKind::Video => Some(asset!("/assets/icons/video.png")),
        IconKind::Archive => Some(asset!("/assets/icons/archive.png")),
        IconKind::Layers => Some(asset!("/assets/icons/layers.png")),
        IconKind::Share => Some(asset!("/assets/icons/share.png")),
        _ => None,
    }
}

#[component]
pub fn Icon(
    kind: IconKind,
    #[props(default = 18)] size: u32,
    #[props(default = String::new())] class: String,
) -> Element {
    if let Some(img_asset) = isometric_asset(kind) {
        let img_class = if class.is_empty() {
            "ui-icon ui-icon-img".to_string()
        } else {
            format!("ui-icon ui-icon-img {class}")
        };
        return rsx! {
            img {
                class: "{img_class}",
                src: "{img_asset}",
                width: "{size}",
                height: "{size}",
                alt: "",
                "aria-hidden": "true",
            }
        };
    }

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
            stroke_width: "1.5",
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
                    path { d: "M7 5.5v13a1 1 0 0 0 1.5.86l11-6.5a1 1 0 0 0 0-1.72l-11-6.5A1 1 0 0 0 7 5.5Z" }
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
                    path { d: "M12 3a9 9 0 1 0 7.8 4.5" }
                    path { d: "M20 3v5h-5" }
                    path { d: "M9.5 10v4" }
                    rect { x: "12", y: "10", width: "3.5", height: "4", rx: "1.5" }
                },
                IconKind::Forward10 => rsx! {
                    path { d: "M12 3a9 9 0 1 1-7.8 4.5" }
                    path { d: "M4 3v5h5" }
                    path { d: "M9.5 10v4" }
                    rect { x: "12", y: "10", width: "3.5", height: "4", rx: "1.5" }
                },
                IconKind::Pause => rsx! {
                    path { d: "M8 5v14m8-14v14" }
                },
                IconKind::Maximize => rsx! {
                    path { d: "M4 9V4m0 0h5M4 4l5 5m11-5h-5m5 0v5m0-5-5 5M4 15v5m0 0h5m-5 0 5-5m11 5h-5m5 0v-5m0 5-5-5" }
                },
                IconKind::Minimize => rsx! {
                    path { d: "M9 4v5m0 0H4M9 9 4 4m6-5v5m0 0h5m-5 0 5-4M9 20v-5m0 0H4m5 0-5 5m6 0v-5m0 0h5m-5 0 5 5" }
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
            }
        }
    }
}
