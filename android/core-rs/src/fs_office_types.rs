//! Shared limits, preview response types, and low-level OOXML/ZIP helpers for s_office.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

pub(crate) const MAX_OFFICE_XML_BYTES: u64 = 12 * 1024 * 1024;
pub(crate) const MAX_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_DOCX_BLOCKS: usize = 600;
pub(crate) const MAX_DOCX_IMAGES: usize = 20;
pub(crate) const MAX_SLIDE_IMAGES: usize = 16;
pub(crate) const MAX_SLIDE_ELEMENTS: usize = 120;
pub(crate) const MAX_LINKS_PER_SECTION: usize = 24;
pub(crate) const MAX_XLSX_SHEETS: usize = 10;
pub(crate) const MAX_XLSX_ROWS: usize = 200;
pub(crate) const MAX_XLSX_COLS: usize = 40;
pub(crate) const MAX_PPTX_SLIDES: usize = 120;
pub(crate) const EMU_PER_PX: f64 = 9525.0;

/// Classify an OOXML `prstGeom` preset value into an element kind for rendering.
///
/// Arrow/connector/callout shapes need special SVG/CSS rendering in the frontend;
/// plain shapes (rect, ellipse, etc.) keep their existing `rect` kind.
pub(crate) fn shape_kind_from_prst(prst: &str) -> &'static str {
    match prst {
        // Straight arrows
        "rightArrow" | "leftArrow" | "upArrow" | "downArrow" => "arrow",
        // Bent arrows
        "bentUpArrow" | "bentDownArrow" | "bentRightArrow" | "bentLeftArrow" => "arrow",
        // Curved / circular arrows
        "curvedDownArrow" | "curvedUpArrow" | "circularArrow" | "uturnArrow" => "arrow",
        // Connector lines
        "line" | "lineInv" => "connector",
        // Callout shapes
        "rectangularCallout" | "roundedRectangularCallout" | "ovalCallout" |
        "cloudCallout" | "lineCallout" | "lineCalloutWithBorder" |
        "lineCalloutWithAccentAndBorder" | "lineCallout2" | "lineCallout2WithAccentAndBorder" |
        "lineCallout4" | "lineCallout4WithAccentAndBorder" | "downArrowCallout" |
        "leftArrowCallout" | "upArrowCallout" | "rightArrowCallout" =>
        "callout",
        // Basic geometric shapes stay as "rect" (filled box)
        _ => "rect",
    }
}

#[derive(Debug, Deserialize)]
pub struct FsOfficeQuery {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct FsOfficeMediaQuery {
    pub path: String,
    pub entry: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OfficeTextRun {
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub color: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OfficeSlideElement {
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub text: String,
    pub fill: String,
    pub color: String,
    pub font_size: f64,
    pub font_family: String,
    pub bold: bool,
    pub align: String,
    pub src: String,
    pub shape: String,
    pub no_wrap: bool,
    pub line_spacing: f64,
    pub runs: Vec<OfficeTextRun>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OfficePreviewBlock {
    pub kind: String,
    pub text: String,
    pub runs: Vec<OfficeTextRun>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OfficePreviewSection {
    pub title: String,
    pub blocks: Vec<OfficePreviewBlock>,
    pub rows: Vec<Vec<String>>,
    pub images: Vec<String>,
    pub links: Vec<String>,
    pub bg_color: String,
    pub elements: Vec<OfficeSlideElement>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OfficePreviewResponse {
    pub kind: String,
    pub sections: Vec<OfficePreviewSection>,
    pub truncated: bool,
    pub slide_w: f64,
    pub slide_h: f64,
}

pub(crate) fn local_name(raw: &[u8]) -> &[u8] {
    raw.rsplit(|b| *b == b':').next().unwrap_or(raw)
}

pub(crate) fn pct_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

pub(crate) fn office_media_url(raw_path: &str, entry_name: &str) -> String {
    format!(
        "/api/fs/office-media?path={}&entry={}",
        pct_encode(raw_path),
        pct_encode(entry_name)
    )
}

pub(crate) fn image_mime_for_path(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

pub(crate) fn is_safe_office_media_entry(entry: &str) -> bool {
    !entry.contains("..")
        && (entry.starts_with("word/media/") || entry.starts_with("ppt/media/"))
        && image_mime_for_path(entry).is_some()
}

pub(crate) fn read_zip_text(archive: &mut ZipArchive<File>, name: &str) -> Result<String, String> {
    let entry = archive
        .by_name(name)
        .map_err(|_| format!("Missing archive entry: {name}"))?;
    let mut limited = entry.take(MAX_OFFICE_XML_BYTES);
    let mut buf = Vec::new();
    limited
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading {name}: {e}"))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) fn resolve_zip_rel_path(base_dir: &str, target: &str) -> String {
    let clean = target.replace('\\', "/");
    if let Some(stripped) = clean.strip_prefix('/') {
        return stripped.to_string();
    }
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in clean.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

pub(crate) fn has_valid_zip_image(archive: &mut ZipArchive<File>, entry_name: &str) -> bool {
    if !is_safe_office_media_entry(entry_name) {
        return false;
    }
    archive
        .by_name(entry_name)
        .map(|e| e.size() > 0 && e.size() <= MAX_IMAGE_BYTES)
        .unwrap_or(false)
}

/// Parses an OOXML `.rels` file and returns `(media_paths, external_links, rid_to_media)`.
pub(crate) fn parse_rels(
    archive: &mut ZipArchive<File>,
    rels_path: &str,
    base_dir: &str,
    max_images: usize,
) -> (Vec<String>, Vec<String>, HashMap<String, String>) {
    let Ok(xml) = read_zip_text(archive, rels_path) else {
        return (Vec::new(), Vec::new(), HashMap::new());
    };
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    let mut media_paths = Vec::new();
    let mut links = Vec::new();
    let mut rid_map = HashMap::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == b"Relationship" =>
            {
                let mut rid = String::new();
                let mut rel_type = String::new();
                let mut target = String::new();
                let mut target_mode = String::new();
                for attr in e.attributes().flatten() {
                    match local_name(attr.key.as_ref()) {
                        b"Id" => {
                            if let Ok(v) = attr.unescape_value() {
                                rid = v.into_owned();
                            }
                        }
                        b"Type" => {
                            if let Ok(v) = attr.unescape_value() {
                                rel_type = v.into_owned();
                            }
                        }
                        b"Target" => {
                            if let Ok(v) = attr.unescape_value() {
                                target = v.into_owned();
                            }
                        }
                        b"TargetMode" => {
                            if let Ok(v) = attr.unescape_value() {
                                target_mode = v.into_owned();
                            }
                        }
                        _ => {}
                    }
                }
                let rt_low = rel_type.to_ascii_lowercase();
                if target_mode.eq_ignore_ascii_case("external")
                    && (rt_low.contains("hyperlink")
                        || target.starts_with("http://")
                        || target.starts_with("https://"))
                {
                    let trimmed = target.trim();
                    if (trimmed.starts_with("http://")
                        || trimmed.starts_with("https://")
                        || trimmed.starts_with("mailto:"))
                        && !links.contains(&trimmed.to_string())
                        && links.len() < MAX_LINKS_PER_SECTION
                    {
                        links.push(trimmed.to_string());
                    }
                } else if rt_low.contains("/image") {
                    let resolved = resolve_zip_rel_path(base_dir, &target);
                    if !rid.is_empty() {
                        rid_map.insert(rid, resolved.clone());
                    }
                    if media_paths.len() < max_images && !media_paths.contains(&resolved) {
                        media_paths.push(resolved);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    (media_paths, links, rid_map)
}

pub(crate) fn parse_slide_size(archive: &mut ZipArchive<File>) -> (f64, f64) {
    let Ok(xml) = read_zip_text(archive, "ppt/presentation.xml") else {
        return (960.0, 540.0);
    };
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == b"sldSz" =>
            {
                let mut cx = 0.0_f64;
                let mut cy = 0.0_f64;
                for attr in e.attributes().flatten() {
                    match local_name(attr.key.as_ref()) {
                        b"cx" => {
                            if let Ok(v) = attr.unescape_value() {
                                cx = v.parse::<f64>().unwrap_or(0.0);
                            }
                        }
                        b"cy" => {
                            if let Ok(v) = attr.unescape_value() {
                                cy = v.parse::<f64>().unwrap_or(0.0);
                            }
                        }
                        _ => {}
                    }
                }
                if cx > 0.0 && cy > 0.0 {
                    return (cx / EMU_PER_PX, cy / EMU_PER_PX);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    (960.0, 540.0)
}

pub(crate) fn hex_from_srgb_attr(e: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == b"val" {
            if let Ok(v) = attr.unescape_value() {
                let t = v.trim().trim_start_matches('#');
                if t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Some(format!("#{t}"));
                }
            }
        }
    }
    None
}

pub(crate) fn attr_f64(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<f64> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == key {
            if let Ok(v) = attr.unescape_value() {
                return v.parse::<f64>().ok();
            }
        }
    }
    None
}

pub(crate) fn attr_str(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == key {
            if let Ok(v) = attr.unescape_value() {
                return Some(v.into_owned());
            }
        }
    }
    None
}

