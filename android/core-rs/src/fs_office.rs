//! Bounded, read-only Office document preview extractor for DOCX, XLSX, and PPTX.
//! Phase 1 PPTX canvas: extracts slide size, backgrounds, and exact (x, y, w, h)
//! positioned text boxes, solid fills, and embedded images (inspired by deckcraft).
//! Reuses existing `zip` + `quick-xml` crates with zero new dependencies.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use axum::extract::Query;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::fs_manager::{json_error, validate_fs_path};

const MAX_OFFICE_XML_BYTES: u64 = 12 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DOCX_BLOCKS: usize = 600;
const MAX_DOCX_IMAGES: usize = 20;
const MAX_SLIDE_IMAGES: usize = 16;
const MAX_SLIDE_ELEMENTS: usize = 120;
const MAX_LINKS_PER_SECTION: usize = 24;
const MAX_XLSX_SHEETS: usize = 10;
const MAX_XLSX_ROWS: usize = 200;
const MAX_XLSX_COLS: usize = 40;
const MAX_PPTX_SLIDES: usize = 120;
const EMU_PER_PX: f64 = 9525.0;

/// Classify an OOXML `prstGeom` preset value into an element kind for rendering.
///
/// Arrow/connector/callout shapes need special SVG/CSS rendering in the frontend;
/// plain shapes (rect, ellipse, etc.) keep their existing `rect` kind.
fn shape_kind_from_prst(prst: &str) -> &'static str {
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

fn local_name(raw: &[u8]) -> &[u8] {
    raw.rsplit(|b| *b == b':').next().unwrap_or(raw)
}

fn pct_encode(input: &str) -> String {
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

fn office_media_url(raw_path: &str, entry_name: &str) -> String {
    format!(
        "/api/fs/office-media?path={}&entry={}",
        pct_encode(raw_path),
        pct_encode(entry_name)
    )
}

fn image_mime_for_path(path: &str) -> Option<&'static str> {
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

fn is_safe_office_media_entry(entry: &str) -> bool {
    !entry.contains("..")
        && (entry.starts_with("word/media/") || entry.starts_with("ppt/media/"))
        && image_mime_for_path(entry).is_some()
}

fn read_zip_text(archive: &mut ZipArchive<File>, name: &str) -> Result<String, String> {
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

fn resolve_zip_rel_path(base_dir: &str, target: &str) -> String {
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

fn has_valid_zip_image(archive: &mut ZipArchive<File>, entry_name: &str) -> bool {
    if !is_safe_office_media_entry(entry_name) {
        return false;
    }
    archive
        .by_name(entry_name)
        .map(|e| e.size() > 0 && e.size() <= MAX_IMAGE_BYTES)
        .unwrap_or(false)
}

/// Parses an OOXML `.rels` file and returns `(media_paths, external_links, rid_to_media)`.
fn parse_rels(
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

fn parse_slide_size(archive: &mut ZipArchive<File>) -> (f64, f64) {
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

fn hex_from_srgb_attr(e: &quick_xml::events::BytesStart<'_>) -> Option<String> {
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

fn attr_f64(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<f64> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == key {
            if let Ok(v) = attr.unescape_value() {
                return v.parse::<f64>().ok();
            }
        }
    }
    None
}

fn attr_str(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == key {
            if let Ok(v) = attr.unescape_value() {
                return Some(v.into_owned());
            }
        }
    }
    None
}

fn parse_docx(path: &Path, raw_path: &str) -> Result<OfficePreviewResponse, (StatusCode, String)> {
    let file = File::open(path).map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot open file: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Not a valid DOCX archive: {e}")))?;
    let xml = read_zip_text(&mut archive, "word/document.xml")
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();

    let mut blocks: Vec<OfficePreviewBlock> = Vec::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut truncated = false;

    #[derive(Default)]
    struct DocxTable {
        rows: Vec<Vec<String>>,
        cur_row: Vec<String>,
    }
    let mut table_stack: Vec<DocxTable> = Vec::new();
    let mut cell_stack: Vec<String> = Vec::new();

    let mut in_p = false;
    let mut p_text = String::new();
    let mut p_kind = "paragraph";
    let mut p_runs: Vec<OfficeTextRun> = Vec::new();
    let mut pages: Vec<OfficePreviewSection> = Vec::new();
    let mut page_break_pending = false;
    let mut in_t = false;
    let mut in_r = false;
    let mut r_font = String::new();
    let mut r_size = 0.0_f64;
    let mut r_color = String::new();
    let mut r_bold = false;
    let mut r_italic = false;
    let mut r_underline = false;
    let mut r_text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                b"tbl" => table_stack.push(DocxTable::default()),
                b"tr" if !table_stack.is_empty() => {
                    if let Some(t) = table_stack.last_mut() {
                        t.cur_row.clear();
                    }
                }
                b"tc" if !table_stack.is_empty() => cell_stack.push(String::new()),
                b"p" => {
                    in_p = true;
                    p_text.clear();
                    p_runs.clear();
                    p_kind = "paragraph";
                }
                b"r" if in_p && table_stack.is_empty() => {
                    in_r = true;
                    r_font.clear();
                    r_size = 0.0;
                    r_color.clear();
                    r_bold = false;
                    r_italic = false;
                    r_underline = false;
                    r_text.clear();
                }
                b"numPr" if in_p && table_stack.is_empty() => p_kind = "list",
                b"t" if in_p => in_t = true,
                b"b" if in_r => r_bold = attr_str(e, b"val").as_deref() != Some("0"),
                b"i" if in_r => r_italic = attr_str(e, b"val").as_deref() != Some("0"),
                b"u" if in_r => r_underline = attr_str(e, b"val").as_deref() != Some("none"),
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                b"pStyle" if in_p && table_stack.is_empty() => {
                    if let Some(v) = attr_str(e, b"val") {
                        let vl = v.to_ascii_lowercase();
                        if vl.contains("heading") || vl.contains("title") {
                            p_kind = "heading";
                        }
                    }
                }
                b"rFonts" if in_r => {
                    if let Some(f) = attr_str(e, b"ascii").or_else(|| attr_str(e, b"hAnsi")) {
                        r_font = f;
                    }
                }
                b"sz" if in_r => {
                    if let Some(half_pt) = attr_f64(e, b"val") {
                        r_size = (half_pt / 2.0) * (96.0 / 72.0);
                    }
                }
                b"color" if in_r => {
                    if let Some(val) = attr_str(e, b"val") {
                        let t = val.trim().trim_start_matches('#');
                        if t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
                            r_color = format!("#{t}");
                        }
                    }
                }
                b"b" if in_r => r_bold = attr_str(e, b"val").as_deref() != Some("0"),
                b"i" if in_r => r_italic = attr_str(e, b"val").as_deref() != Some("0"),
                b"u" if in_r => r_underline = attr_str(e, b"val").as_deref() != Some("none"),
                b"numPr" if in_p && table_stack.is_empty() => p_kind = "list",
                b"tab" if in_p => {
                    p_text.push(' ');
                    if in_r { r_text.push(' '); }
                }
                b"lastRenderedPageBreak" if table_stack.is_empty() => {
                    page_break_pending = true;
                }
                b"sectPr" if in_p && table_stack.is_empty() => {
                    page_break_pending = true;
                }
                b"br" if in_p => {
                    if table_stack.is_empty() && attr_str(e, b"type").as_deref() == Some("page") {
                        page_break_pending = true;
                    } else {
                        p_text.push('\n');
                        if in_r { r_text.push('\n'); }
                    }
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_t => {
                if let Ok(txt) = e.unescape() {
                    p_text.push_str(&txt);
                    if in_r {
                        r_text.push_str(&txt);
                    }
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                b"t" => in_t = false,
                b"r" if in_r => {
                    in_r = false;
                    if !r_text.is_empty() && table_stack.is_empty() {
                        p_runs.push(OfficeTextRun {
                            text: r_text.clone(),
                            font_family: r_font.clone(),
                            font_size: r_size,
                            color: r_color.clone(),
                            bold: r_bold,
                            italic: r_italic,
                            underline: r_underline,
                        });
                    }
                    r_text.clear();
                }
                b"p" => {
                    in_p = false;
                    in_t = false;
                    in_r = false;
                    let trimmed = p_text.trim();
                    if let Some(cell) = cell_stack.last_mut() {
                        if !trimmed.is_empty() {
                            if !cell.is_empty() {
                                cell.push('\n');
                            }
                            cell.push_str(trimmed);
                        }
                    } else if !trimmed.is_empty() {
                        if blocks.len() < MAX_DOCX_BLOCKS {
                            blocks.push(OfficePreviewBlock {
                                kind: p_kind.to_string(),
                                text: trimmed.to_string(),
                                runs: std::mem::take(&mut p_runs),
                            });
                            if page_break_pending && pages.len() < 120 {
                                page_break_pending = false;
                                let pnum = pages.len() + 1;
                                pages.push(OfficePreviewSection {
                                    title: format!("Page {pnum}"),
                                    blocks: std::mem::take(&mut blocks),
                                    ..Default::default()
                                });
                            }
                        } else {
                            truncated = true;
                        }
                    } else if page_break_pending && !blocks.is_empty() && pages.len() < 120 {
                        page_break_pending = false;
                        let pnum = pages.len() + 1;
                        pages.push(OfficePreviewSection {
                            title: format!("Page {pnum}"),
                            blocks: std::mem::take(&mut blocks),
                            ..Default::default()
                        });
                    }
                    p_text.clear();
                    p_runs.clear();
                }
                b"tc" if !table_stack.is_empty() => {
                    if let Some(cell) = cell_stack.pop() {
                        if let Some(t) = table_stack.last_mut() {
                            if t.cur_row.len() < MAX_XLSX_COLS {
                                t.cur_row.push(cell.trim().to_string());
                            }
                        }
                    }
                }
                b"tr" if !table_stack.is_empty() => {
                    if let Some(t) = table_stack.last_mut() {
                        if t.cur_row.iter().any(|c| !c.is_empty()) {
                            if t.rows.len() < MAX_XLSX_ROWS {
                                let mut row = std::mem::take(&mut t.cur_row);
                                if row.len() > 40 {
                                    row.truncate(40);
                                }
                                t.rows.push(row);
                            } else {
                                truncated = true;
                            }
                        }
                        t.cur_row.clear();
                    }
                }
                b"tbl" if !table_stack.is_empty() => {
                    if let Some(t) = table_stack.pop() {
                        if let Some(parent_cell) = cell_stack.last_mut() {
                            if !t.rows.is_empty() {
                                if !parent_cell.is_empty() {
                                    parent_cell.push('\n');
                                }
                                parent_cell.push_str("↳ Nested table:");
                                for row in &t.rows {
                                    parent_cell.push_str("\n↳ ");
                                    parent_cell.push_str(&row.join(" | "));
                                }
                            }
                        } else {
                            for row in t.rows {
                                if table_rows.len() < MAX_XLSX_ROWS {
                                    table_rows.push(row);
                                } else {
                                    truncated = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let (mut media_paths, links, _) = parse_rels(
        &mut archive,
        "word/_rels/document.xml.rels",
        "word",
        MAX_DOCX_IMAGES,
    );
    if media_paths.is_empty() {
        for i in 0..archive.len() {
            if media_paths.len() >= MAX_DOCX_IMAGES {
                break;
            }
            if let Ok(entry) = archive.by_index(i) {
                let name = entry.name().to_string();
                if name.starts_with("word/media/") && image_mime_for_path(&name).is_some() {
                    media_paths.push(name);
                }
            }
        }
    }
    let images: Vec<String> = media_paths
        .iter()
        .filter(|p| has_valid_zip_image(&mut archive, p))
        .map(|p| office_media_url(raw_path, p))
        .collect();

    if !blocks.is_empty() || pages.is_empty() {
        let title = if pages.is_empty() {
            "Document".to_string()
        } else {
            format!("Page {}", pages.len() + 1)
        };
        pages.push(OfficePreviewSection {
            title,
            blocks,
            rows: table_rows,
            images,
            links,
            ..Default::default()
        });
    } else if let Some(last) = pages.last_mut() {
        last.rows = table_rows;
        last.images = images;
        last.links = links;
    }

    Ok(OfficePreviewResponse {
        kind: "docx".to_string(),
        sections: pages,
        truncated,
        ..Default::default()
    })
}

fn col_letters_to_index(cell_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut seen = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            seen = true;
            col = col.checked_mul(26)?.checked_add((b.to_ascii_uppercase() - b'A') as usize + 1)?;
        } else {
            break;
        }
    }
    if seen && col > 0 { Some(col - 1) } else { None }
}

fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut cur = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                b"si" => {
                    in_si = true;
                    cur.clear();
                }
                b"t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_t => {
                if let Ok(txt) = e.unescape() {
                    cur.push_str(&txt);
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                b"t" => in_t = false,
                b"si" => {
                    in_si = false;
                    strings.push(cur.clone());
                    cur.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    strings
}

fn parse_xlsx_sheet_names(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut names = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == b"sheet" =>
            {
                if let Some(v) = attr_str(e, b"name") {
                    names.push(v);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    names
}

fn parse_xlsx(path: &Path) -> Result<OfficePreviewResponse, (StatusCode, String)> {
    let file = File::open(path).map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot open file: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Not a valid XLSX archive: {e}")))?;

    let shared = read_zip_text(&mut archive, "xl/sharedStrings.xml")
        .map(|x| parse_shared_strings(&x))
        .unwrap_or_default();

    let sheet_names = read_zip_text(&mut archive, "xl/workbook.xml")
        .map(|x| parse_xlsx_sheet_names(&x))
        .unwrap_or_default();

    let mut sheet_paths: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if let Some(rest) = name.strip_prefix("xl/worksheets/sheet") {
                if let Some(num_str) = rest.strip_suffix(".xml") {
                    if let Ok(num) = num_str.parse::<usize>() {
                        sheet_paths.push((num, name));
                    }
                }
            }
        }
    }
    sheet_paths.sort_by_key(|(n, _)| *n);

    let mut truncated = false;
    if sheet_paths.len() > MAX_XLSX_SHEETS {
        truncated = true;
        sheet_paths.truncate(MAX_XLSX_SHEETS);
    }

    let mut sections = Vec::new();
    for (idx, (num, entry_name)) in sheet_paths.into_iter().enumerate() {
        let Ok(xml) = read_zip_text(&mut archive, &entry_name) else {
            continue;
        };
        let mut reader = Reader::from_str(&xml);
        let mut buf = Vec::new();
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut cur_row: Vec<String> = Vec::new();
        let mut in_row = false;
        let mut in_c = false;
        let mut in_v = false;
        let mut in_t = false;
        let mut c_type = String::new();
        let mut c_col: Option<usize> = None;
        let mut c_val = String::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                    b"row" => {
                        in_row = true;
                        cur_row.clear();
                    }
                    b"c" if in_row => {
                        in_c = true;
                        c_type = attr_str(e, b"t").unwrap_or_default();
                        c_col = attr_str(e, b"r").and_then(|r| col_letters_to_index(&r));
                        c_val.clear();
                    }
                    b"v" if in_c => in_v = true,
                    b"t" if in_c => in_t = true,
                    _ => {}
                },
                Ok(Event::Text(ref e)) if in_v || in_t => {
                    if let Ok(txt) = e.unescape() {
                        c_val.push_str(&txt);
                    }
                }
                Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                    b"v" => in_v = false,
                    b"t" => in_t = false,
                    b"c" if in_c => {
                        in_c = false;
                        let resolved = if c_type == "s" {
                            c_val
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| shared.get(i).cloned())
                                .unwrap_or_default()
                        } else if c_type == "b" {
                            if c_val.trim() == "1" { "TRUE".to_string() } else { "FALSE".to_string() }
                        } else {
                            c_val.trim().to_string()
                        };
                        let target_col = c_col.unwrap_or(cur_row.len());
                        if target_col < MAX_XLSX_COLS {
                            while cur_row.len() < target_col {
                                cur_row.push(String::new());
                            }
                            if cur_row.len() == target_col {
                                cur_row.push(resolved);
                            } else {
                                cur_row[target_col] = resolved;
                            }
                        } else {
                            truncated = true;
                        }
                    }
                    b"row" if in_row => {
                        in_row = false;
                        if cur_row.iter().any(|c| !c.is_empty()) {
                            if rows.len() < MAX_XLSX_ROWS {
                                rows.push(cur_row.clone());
                            } else {
                                truncated = true;
                            }
                        }
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }

        let title = sheet_names
            .get(idx)
            .cloned()
            .unwrap_or_else(|| format!("Sheet {num}"));
        sections.push(OfficePreviewSection {
            title,
            rows,
            ..Default::default()
        });
    }

    Ok(OfficePreviewResponse {
        kind: "xlsx".to_string(),
        sections,
        truncated,
        ..Default::default()
    })
}

fn parse_theme_colors(archive: &mut ZipArchive<File>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(xml) = read_zip_text(archive, "ppt/theme/theme1.xml") else {
        return map;
    };
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    let mut in_scheme = false;
    let mut font_scope = 0_u8; // 1 = majorFont, 2 = minorFont
    let mut cur_key = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                if ln == b"clrScheme" {
                    in_scheme = true;
                } else if ln == b"majorFont" {
                    font_scope = 1;
                } else if ln == b"minorFont" {
                    font_scope = 2;
                } else if ln == b"latin" && font_scope != 0 {
                    if let Some(tf) = attr_str(e, b"typeface") {
                        let key = if font_scope == 1 { "__mj" } else { "__mn" };
                        if !tf.trim().is_empty() && !map.contains_key(key) {
                            map.insert(key.to_string(), tf);
                        }
                    }
                } else if in_scheme && cur_key.is_empty() {
                    cur_key = String::from_utf8_lossy(ln).to_ascii_lowercase();
                } else if in_scheme && !cur_key.is_empty() {
                    if ln == b"srgbClr" {
                        if let Some(hex) = hex_from_srgb_attr(e) {
                            map.insert(cur_key.clone(), hex);
                        }
                    } else if ln == b"sysClr" {
                        if let Some(last) = attr_str(e, b"lastClr") {
                            let t = last.trim().trim_start_matches('#');
                            if t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
                                map.insert(cur_key.clone(), format!("#{t}"));
                            }
                        }
                    }
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                if ln == b"latin" && font_scope != 0 {
                    if let Some(tf) = attr_str(e, b"typeface") {
                        let key = if font_scope == 1 { "__mj" } else { "__mn" };
                        if !tf.trim().is_empty() && !map.contains_key(key) {
                            map.insert(key.to_string(), tf);
                        }
                    }
                } else if in_scheme && !cur_key.is_empty() {
                    if ln == b"srgbClr" {
                        if let Some(hex) = hex_from_srgb_attr(e) {
                            map.insert(cur_key.clone(), hex);
                        }
                    } else if ln == b"sysClr" {
                        if let Some(last) = attr_str(e, b"lastClr") {
                            let t = last.trim().trim_start_matches('#');
                            if t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
                                map.insert(cur_key.clone(), format!("#{t}"));
                            }
                        }
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                if ln == b"clrScheme" {
                    in_scheme = false;
                    cur_key.clear();
                } else if ln == b"majorFont" || ln == b"minorFont" {
                    font_scope = 0;
                } else if in_scheme && String::from_utf8_lossy(ln).to_ascii_lowercase() == cur_key {
                    cur_key.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    for (alias, target) in [("tx1", "dk1"), ("bg1", "lt1"), ("tx2", "dk2"), ("bg2", "lt2")] {
        if !map.contains_key(alias) {
            if let Some(v) = map.get(target).cloned() {
                map.insert(alias.to_string(), v);
            }
        }
    }
    map
}

fn resolve_theme_font(raw: &str, theme_colors: &HashMap<String, String>) -> String {
    let t = raw.trim();
    match t {
        "+mj-lt" | "+mj-ea" | "+mj-cs" => theme_colors.get("__mj").cloned().unwrap_or_default(),
        "+mn-lt" | "+mn-ea" | "+mn-cs" => theme_colors.get("__mn").cloned().unwrap_or_default(),
        _ => t.to_string(),
    }
}

#[derive(Debug, Clone, Default)]
struct PlaceholderMetrics {
    ph_type: String,
    ph_idx: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    font_size: f64,
    font_family: String,
    color: String,
    bold: bool,
    align: String,
    no_wrap: bool,
    line_spacing: f64,
}

fn align_from_ooxml(algn: &str) -> String {
    match algn.trim() {
        "ctr" => "center".to_string(),
        "r" => "right".to_string(),
        _ => "left".to_string(),
    }
}

fn tx_style_key(ph_type: &str) -> &'static str {
    match ph_type {
        "title" | "ctrTitle" => "titleStyle",
        "body" | "obj" | "" => "bodyStyle",
        _ => "otherStyle",
    }
}

fn merge_placeholder_metrics(base: &mut PlaceholderMetrics, over: &PlaceholderMetrics) {
    if over.w > 1.0 && over.h > 1.0 {
        base.x = over.x;
        base.y = over.y;
        base.w = over.w;
        base.h = over.h;
    }
    if over.font_size > 0.0 {
        base.font_size = over.font_size;
    }
    if !over.font_family.is_empty() {
        base.font_family = over.font_family.clone();
    }
    if !over.color.is_empty() {
        base.color = over.color.clone();
    }
    if over.bold {
        base.bold = true;
    }
    if !over.align.is_empty() {
        base.align = over.align.clone();
    }
    if over.no_wrap {
        base.no_wrap = true;
    }
    if over.line_spacing > 0.0 {
        base.line_spacing = over.line_spacing;
    }
}

fn match_placeholder<'a>(
    phs: &'a [PlaceholderMetrics],
    ph_type: &str,
    ph_idx: &str,
) -> Option<&'a PlaceholderMetrics> {
    if phs.is_empty() {
        return None;
    }
    if !ph_idx.is_empty() {
        for ph in phs {
            if ph.ph_idx == ph_idx
                && (ph_type.is_empty() || ph.ph_type.is_empty() || ph.ph_type == ph_type)
            {
                return Some(ph);
            }
        }
        for ph in phs {
            if ph.ph_idx == ph_idx {
                return Some(ph);
            }
        }
    }
    if !ph_type.is_empty() {
        for ph in phs {
            if ph.ph_type == ph_type {
                return Some(ph);
            }
        }
        if ph_type == "title" || ph_type == "ctrTitle" {
            for ph in phs {
                if ph.ph_type == "title" || ph.ph_type == "ctrTitle" {
                    return Some(ph);
                }
            }
        }
    }
    if ph_type.is_empty() && ph_idx.is_empty() {
        for ph in phs {
            if ph.ph_type.is_empty() || ph.ph_type == "body" || ph.ph_type == "obj" {
                return Some(ph);
            }
        }
    }
    None
}

fn parse_master_tx_styles(
    xml: &str,
    theme_colors: &HashMap<String, String>,
) -> HashMap<String, PlaceholderMetrics> {
    let mut out = HashMap::new();
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut cur_key = String::new();
    let mut started = false;
    let mut cur = PlaceholderMetrics::default();
    let mut in_run_depth: u32 = 0;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                match ln {
                    b"titleStyle" | b"bodyStyle" | b"otherStyle" => {
                        cur_key = String::from_utf8_lossy(ln).into_owned();
                        started = false;
                        cur = PlaceholderMetrics::default();
                        in_run_depth = 0;
                    }
                    b"lvl1pPr" | b"pPr" if !cur_key.is_empty() && !started => {
                        started = true;
                        if let Some(a) = attr_str(e, b"algn") {
                            cur.align = align_from_ooxml(&a);
                        }
                    }
                    b"spcPct" if started => {
                        if cur.line_spacing == 0.0 {
                            if let Some(v) = attr_f64(e, b"val") {
                                let ratio = v / 100_000.0;
                                if (0.5..=3.0).contains(&ratio) {
                                    cur.line_spacing = ratio;
                                }
                            }
                        }
                    }
                    b"defRPr" | b"rPr" if started => {
                        in_run_depth += 1;
                        if cur.font_size == 0.0 {
                            if let Some(sz) = attr_f64(e, b"sz") {
                                cur.font_size = (sz / 100.0) * (96.0 / 72.0);
                            }
                        }
                        if attr_str(e, b"b").as_deref() == Some("1") {
                            cur.bold = true;
                        }
                    }
                    b"latin" if in_run_depth > 0 => {
                        if let Some(raw_tf) = attr_str(e, b"typeface") {
                            let tf = resolve_theme_font(&raw_tf, theme_colors);
                            if !tf.is_empty() && cur.font_family.is_empty() {
                                cur.font_family = tf;
                            }
                        }
                    }
                    b"srgbClr" if in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(hex) = hex_from_srgb_attr(e) {
                                cur.color = hex;
                            }
                        }
                    }
                    b"schemeClr" if in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(name) = attr_str(e, b"val") {
                                if let Some(hex) =
                                    theme_colors.get(&name.to_ascii_lowercase()).cloned()
                                {
                                    cur.color = hex;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                match ln {
                    b"lvl1pPr" | b"pPr" if !cur_key.is_empty() && !started => {
                        started = true;
                        if let Some(a) = attr_str(e, b"algn") {
                            cur.align = align_from_ooxml(&a);
                        }
                    }
                    b"spcPct" if started => {
                        if cur.line_spacing == 0.0 {
                            if let Some(v) = attr_f64(e, b"val") {
                                let ratio = v / 100_000.0;
                                if (0.5..=3.0).contains(&ratio) {
                                    cur.line_spacing = ratio;
                                }
                            }
                        }
                    }
                    b"defRPr" | b"rPr" if started => {
                        if cur.font_size == 0.0 {
                            if let Some(sz) = attr_f64(e, b"sz") {
                                cur.font_size = (sz / 100.0) * (96.0 / 72.0);
                            }
                        }
                        if attr_str(e, b"b").as_deref() == Some("1") {
                            cur.bold = true;
                        }
                    }
                    b"latin" if in_run_depth > 0 => {
                        if let Some(raw_tf) = attr_str(e, b"typeface") {
                            let tf = resolve_theme_font(&raw_tf, theme_colors);
                            if !tf.is_empty() && cur.font_family.is_empty() {
                                cur.font_family = tf;
                            }
                        }
                    }
                    b"srgbClr" if in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(hex) = hex_from_srgb_attr(e) {
                                cur.color = hex;
                            }
                        }
                    }
                    b"schemeClr" if in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(name) = attr_str(e, b"val") {
                                if let Some(hex) =
                                    theme_colors.get(&name.to_ascii_lowercase()).cloned()
                                {
                                    cur.color = hex;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                match ln {
                    b"defRPr" | b"rPr" if started => {
                        in_run_depth = in_run_depth.saturating_sub(1);
                    }
                    b"titleStyle" | b"bodyStyle" | b"otherStyle" if !cur_key.is_empty() => {
                        out.insert(cur_key.clone(), cur.clone());
                        cur_key.clear();
                        started = false;
                        in_run_depth = 0;
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn parse_layer_placeholders(
    xml: &str,
    inherited: &[PlaceholderMetrics],
    tx_styles: &HashMap<String, PlaceholderMetrics>,
    theme_colors: &HashMap<String, String>,
) -> Vec<PlaceholderMetrics> {
    let mut out = Vec::new();
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut in_sp = false;
    let mut in_sppr = false;
    let mut in_run_depth: u32 = 0;
    let mut has_ph = false;
    let mut cur = PlaceholderMetrics::default();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                match ln {
                    b"sp" => {
                        in_sp = true;
                        in_sppr = false;
                        in_run_depth = 0;
                        has_ph = false;
                        cur = PlaceholderMetrics::default();
                    }
                    b"spPr" if in_sp => in_sppr = true,
                    b"ph" if in_sp => {
                        has_ph = true;
                        if let Some(t) = attr_str(e, b"type") {
                            cur.ph_type = t.trim().to_string();
                        }
                        if let Some(i) = attr_str(e, b"idx") {
                            cur.ph_idx = i.trim().to_string();
                        }
                    }
                    b"off" if in_sp && in_sppr => {
                        cur.x = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        cur.y = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                    b"ext" if in_sp && in_sppr => {
                        cur.w = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        cur.h = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                    b"bodyPr" if in_sp => {
                        if attr_str(e, b"wrap").as_deref() == Some("none") {
                            cur.no_wrap = true;
                        }
                    }
                    b"pPr" | b"lvl1pPr" if in_sp => {
                        if cur.align.is_empty() {
                            if let Some(a) = attr_str(e, b"algn") {
                                cur.align = align_from_ooxml(&a);
                            }
                        }
                    }
                    b"spcPct" if in_sp => {
                        if cur.line_spacing == 0.0 {
                            if let Some(v) = attr_f64(e, b"val") {
                                let ratio = v / 100_000.0;
                                if (0.5..=3.0).contains(&ratio) {
                                    cur.line_spacing = ratio;
                                }
                            }
                        }
                    }
                    b"defRPr" | b"rPr" if in_sp => {
                        in_run_depth += 1;
                        if cur.font_size == 0.0 {
                            if let Some(sz) = attr_f64(e, b"sz") {
                                cur.font_size = (sz / 100.0) * (96.0 / 72.0);
                            }
                        }
                        if attr_str(e, b"b").as_deref() == Some("1") {
                            cur.bold = true;
                        }
                    }
                    b"latin" if in_sp && in_run_depth > 0 => {
                        if let Some(raw_tf) = attr_str(e, b"typeface") {
                            let tf = resolve_theme_font(&raw_tf, theme_colors);
                            if !tf.is_empty() && cur.font_family.is_empty() {
                                cur.font_family = tf;
                            }
                        }
                    }
                    b"srgbClr" if in_sp && in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(hex) = hex_from_srgb_attr(e) {
                                cur.color = hex;
                            }
                        }
                    }
                    b"schemeClr" if in_sp && in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(name) = attr_str(e, b"val") {
                                if let Some(hex) =
                                    theme_colors.get(&name.to_ascii_lowercase()).cloned()
                                {
                                    cur.color = hex;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                match ln {
                    b"ph" if in_sp => {
                        has_ph = true;
                        if let Some(t) = attr_str(e, b"type") {
                            cur.ph_type = t.trim().to_string();
                        }
                        if let Some(i) = attr_str(e, b"idx") {
                            cur.ph_idx = i.trim().to_string();
                        }
                    }
                    b"off" if in_sp && in_sppr => {
                        cur.x = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        cur.y = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                    b"ext" if in_sp && in_sppr => {
                        cur.w = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        cur.h = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                    b"bodyPr" if in_sp => {
                        if attr_str(e, b"wrap").as_deref() == Some("none") {
                            cur.no_wrap = true;
                        }
                    }
                    b"pPr" | b"lvl1pPr" if in_sp => {
                        if cur.align.is_empty() {
                            if let Some(a) = attr_str(e, b"algn") {
                                cur.align = align_from_ooxml(&a);
                            }
                        }
                    }
                    b"spcPct" if in_sp => {
                        if cur.line_spacing == 0.0 {
                            if let Some(v) = attr_f64(e, b"val") {
                                let ratio = v / 100_000.0;
                                if (0.5..=3.0).contains(&ratio) {
                                    cur.line_spacing = ratio;
                                }
                            }
                        }
                    }
                    b"defRPr" | b"rPr" if in_sp => {
                        if cur.font_size == 0.0 {
                            if let Some(sz) = attr_f64(e, b"sz") {
                                cur.font_size = (sz / 100.0) * (96.0 / 72.0);
                            }
                        }
                        if attr_str(e, b"b").as_deref() == Some("1") {
                            cur.bold = true;
                        }
                    }
                    b"latin" if in_sp && in_run_depth > 0 => {
                        if let Some(raw_tf) = attr_str(e, b"typeface") {
                            let tf = resolve_theme_font(&raw_tf, theme_colors);
                            if !tf.is_empty() && cur.font_family.is_empty() {
                                cur.font_family = tf;
                            }
                        }
                    }
                    b"srgbClr" if in_sp && in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(hex) = hex_from_srgb_attr(e) {
                                cur.color = hex;
                            }
                        }
                    }
                    b"schemeClr" if in_sp && in_run_depth > 0 => {
                        if cur.color.is_empty() {
                            if let Some(name) = attr_str(e, b"val") {
                                if let Some(hex) =
                                    theme_colors.get(&name.to_ascii_lowercase()).cloned()
                                {
                                    cur.color = hex;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let ln = local_name(name.as_ref());
                match ln {
                    b"spPr" if in_sp => in_sppr = false,
                    b"defRPr" | b"rPr" if in_sp => {
                        in_run_depth = in_run_depth.saturating_sub(1);
                    }
                    b"sp" if in_sp => {
                        in_sp = false;
                        in_sppr = false;
                        in_run_depth = 0;
                        if has_ph {
                            let mut merged = PlaceholderMetrics::default();
                            if let Some(ts) = tx_styles.get(tx_style_key(&cur.ph_type)) {
                                merge_placeholder_metrics(&mut merged, ts);
                            }
                            if let Some(base) =
                                match_placeholder(inherited, &cur.ph_type, &cur.ph_idx)
                            {
                                merge_placeholder_metrics(&mut merged, base);
                            }
                            merge_placeholder_metrics(&mut merged, &cur);
                            merged.ph_type = cur.ph_type.clone();
                            merged.ph_idx = cur.ph_idx.clone();
                            out.push(merged);
                        }
                        has_ph = false;
                        cur = PlaceholderMetrics::default();
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn load_master_placeholders(
    archive: &mut ZipArchive<File>,
    master_path: &str,
    theme_colors: &HashMap<String, String>,
) -> (Vec<PlaceholderMetrics>, HashMap<String, PlaceholderMetrics>) {
    let Ok(xml) = read_zip_text(archive, master_path) else {
        return (Vec::new(), HashMap::new());
    };
    let tx_styles = parse_master_tx_styles(&xml, theme_colors);
    let phs = parse_layer_placeholders(&xml, &[], &tx_styles, theme_colors);
    (phs, tx_styles)
}

fn load_layout_placeholders(
    archive: &mut ZipArchive<File>,
    layout_path: &str,
    master_phs: &[PlaceholderMetrics],
    tx_styles: &HashMap<String, PlaceholderMetrics>,
    theme_colors: &HashMap<String, String>,
) -> Vec<PlaceholderMetrics> {
    let Ok(xml) = read_zip_text(archive, layout_path) else {
        return Vec::new();
    };
    parse_layer_placeholders(&xml, master_phs, tx_styles, theme_colors)
}

fn fallback_slide_text_rect(
    slide_w: f64,
    slide_h: f64,
    elements: &[OfficeSlideElement],
) -> (f64, f64, f64, f64) {
    let existing_texts = elements.iter().filter(|e| e.kind == "text").count();
    let sx = if slide_w > 10.0 { slide_w / 960.0 } else { 1.0 };
    let sy = if slide_h > 10.0 { slide_h / 540.0 } else { 1.0 };
    if existing_texts == 0 {
        (56.0 * sx, 56.0 * sy, 848.0 * sx, 110.0 * sy)
    } else {
        (
            56.0 * sx,
            (182.0 + (existing_texts.saturating_sub(1) as f64) * 120.0).min(420.0) * sy,
            848.0 * sx,
            300.0 * sy,
        )
    }
}

fn extract_diagram_summary(xml: &str) -> String {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut in_text = false;
    let mut cur = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) if local_name(e.name().as_ref()) == b"t" => {
                in_text = true;
                cur.clear();
            }
            Ok(Event::Text(ref e)) if in_text => {
                if let Ok(txt) = e.unescape() {
                    cur.push_str(&txt);
                }
            }
            Ok(Event::End(ref e)) if local_name(e.name().as_ref()) == b"t" => {
                in_text = false;
                let text = cur.trim().to_string();
                if !text.is_empty() && !lines.contains(&text) && lines.len() < 40 {
                    lines.push(text);
                }
                cur.clear();
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    lines.join("\n")
}

fn extract_chart_summary(xml: &str) -> String {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut title = String::new();
    let mut title_depth = 0_usize;
    let mut in_ser = false;
    let mut in_tx = false;
    let mut in_cat = false;
    let mut in_val = false;
    let mut in_text = false;
    let mut in_v = false;
    let mut cur_text = String::new();
    let mut cur_v = String::new();
    let mut cur_name = String::new();
    let mut cur_cats: Vec<String> = Vec::new();
    let mut cur_vals: Vec<String> = Vec::new();
    let mut series_lines: Vec<String> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                b"title" => title_depth += 1,
                b"ser" => {
                    in_ser = true;
                    in_tx = false;
                    in_cat = false;
                    in_val = false;
                    cur_name.clear();
                    cur_cats.clear();
                    cur_vals.clear();
                }
                b"tx" if in_ser && title_depth == 0 => in_tx = true,
                b"cat" if in_ser => in_cat = true,
                b"val" if in_ser => in_val = true,
                b"t" => {
                    in_text = true;
                    cur_text.clear();
                }
                b"v" => {
                    in_v = true;
                    cur_v.clear();
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) => {
                if in_text || in_v {
                    if let Ok(txt) = e.unescape() {
                        if in_text {
                            cur_text.push_str(&txt);
                        } else {
                            cur_v.push_str(&txt);
                        }
                    }
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                b"t" => {
                    in_text = false;
                    if title_depth > 0 {
                        title.push_str(&cur_text);
                    }
                    cur_text.clear();
                }
                b"v" => {
                    in_v = false;
                    let val = cur_v.trim().to_string();
                    if in_tx {
                        cur_name = val;
                    } else if in_cat {
                        cur_cats.push(val);
                    } else if in_val {
                        cur_vals.push(val);
                    }
                    cur_v.clear();
                }
                b"tx" => in_tx = false,
                b"cat" => in_cat = false,
                b"val" => in_val = false,
                b"ser" => {
                    in_ser = false;
                    if !cur_name.is_empty() || !cur_vals.is_empty() {
                        let name = if cur_name.is_empty() {
                            format!("Series {}", series_lines.len() + 1)
                        } else {
                            cur_name.clone()
                        };
                        let mut line = name;
                        if !cur_vals.is_empty() {
                            line.push_str(": ");
                            for (i, val) in cur_vals.iter().take(12).enumerate() {
                                if i > 0 {
                                    line.push_str(", ");
                                }
                                if let Some(cat) = cur_cats.get(i) {
                                    if !cat.is_empty() {
                                        line.push_str(cat);
                                        line.push_str(" = ");
                                    }
                                }
                                line.push_str(val);
                            }
                        }
                        series_lines.push(line);
                    }
                }
                b"title" => title_depth = title_depth.saturating_sub(1),
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let mut out = Vec::new();
    let clean_title = title.trim();
    if clean_title.is_empty() {
        out.push("Chart".to_string());
    } else {
        out.push(format!("Chart: {clean_title}"));
    }
    out.extend(series_lines.into_iter().take(8));
    out.join("\n")
}

fn collect_slide_specials(
    archive: &mut ZipArchive<File>,
    rels_path: &str,
    base_dir: &str,
) -> HashMap<String, (String, String)> {
    let mut out = HashMap::new();
    let Ok(xml) = read_zip_text(archive, rels_path) else {
        return out;
    };
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    let mut pending: Vec<(String, String, String)> = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == b"Relationship" =>
            {
                let mut rid = String::new();
                let mut rel_type = String::new();
                let mut target = String::new();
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
                        _ => {}
                    }
                }
                let rt = rel_type.to_ascii_lowercase();
                if !rid.is_empty() && !target.is_empty() {
                    if rt.contains("diagramdata") {
                        pending.push((rid, "diagram".to_string(), resolve_zip_rel_path(base_dir, &target)));
                    } else if rt.contains("/chart") {
                        pending.push((rid, "chart".to_string(), resolve_zip_rel_path(base_dir, &target)));
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    for (rid, kind, path) in pending {
        let Ok(special_xml) = read_zip_text(archive, &path) else {
            continue;
        };
        let text = if kind == "chart" {
            extract_chart_summary(&special_xml)
        } else {
            extract_diagram_summary(&special_xml)
        };
        if !text.is_empty() {
            out.insert(rid, (kind, text));
        }
    }
    out
}

fn parse_slide_canvas(
    xml: &str,
    rid_to_url: &HashMap<String, String>,
    theme_colors: &HashMap<String, String>,
    specials: &HashMap<String, (String, String)>,
    layout_phs: &[PlaceholderMetrics],
    slide_w: f64,
    slide_h: f64,
) -> (String, Vec<OfficeSlideElement>, Vec<OfficePreviewBlock>, Vec<Vec<String>>) {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut bg_color = String::new();
    let mut elements = Vec::new();
    let mut blocks = Vec::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();

    let mut in_bg = false;
    let mut in_gframe = false;
    let mut gf_x = 0.0_f64;
    let mut gf_y = 0.0_f64;
    let mut gf_w = 0.0_f64;
    let mut gf_h = 0.0_f64;
    let mut gf_rid = String::new();
    let mut in_sp = false;
    let mut in_pic = false;
    let mut in_tbl = false;
    let mut in_tc = false;
    let mut in_sppr = false;
    let mut in_solid = false;
    let mut in_p = false;
    let mut in_rpr = false;
    let mut in_t = false;

    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut cur_w = 0.0_f64;
    let mut cur_h = 0.0_f64;
    let mut cur_fill = String::new();
    let mut cur_color = String::new();
    let mut cur_font = 0.0_f64;
    let mut cur_font_scale = 1.0_f64;
    let mut cur_no_wrap = false;
    let mut cur_line_spacing = 0.0_f64;
    let mut cur_font_family = String::new();
    let mut cur_bold = false;
    let mut cur_align = "left".to_string();
    let mut cur_align_explicit = false;
    let mut cur_shape = "rect".to_string();
    let mut cur_has_ph = false;
    let mut cur_ph_type = String::new();
    let mut cur_ph_idx = String::new();
    let mut cur_lines: Vec<String> = Vec::new();
    let mut cur_runs: Vec<OfficeTextRun> = Vec::new();
    let mut p_text = String::new();
    let mut p_runs: Vec<OfficeTextRun> = Vec::new();
    let mut p_prefix = String::new();
    let mut auto_num: u32 = 0;
    let mut in_r = false;
    let mut r_font = String::new();
    let mut r_size = 0.0_f64;
    let mut r_color = String::new();
    let mut r_bold = false;
    let mut r_italic = false;
    let mut r_underline = false;
    let mut r_text = String::new();
    let mut cur_rid = String::new();
    let mut in_grpsppr = false;
    let mut grp_stack: Vec<[f64; 8]> = Vec::new();
    let mut cur_trow: Vec<String> = Vec::new();
    let mut cur_cell = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                b"bg" => in_bg = true,
                b"tbl" => in_tbl = true,
                b"tr" if in_tbl => cur_trow.clear(),
                b"tc" if in_tbl => {
                    in_tc = true;
                    cur_cell.clear();
                }
                b"sp" => {
                    in_sp = true;
                    cur_x = 0.0; cur_y = 0.0; cur_w = 0.0; cur_h = 0.0;
                    cur_fill.clear(); cur_color.clear();
                    cur_font = 0.0; cur_bold = false;
                    cur_font_scale = 1.0;
                    cur_no_wrap = false;
                    cur_line_spacing = 0.0;
                    cur_font_family.clear();
                    cur_align = "left".to_string();
                    cur_align_explicit = false;
                    cur_shape = "rect".to_string();
                    cur_has_ph = false;
                    cur_ph_type.clear();
                    cur_ph_idx.clear();
                    cur_lines.clear(); cur_runs.clear();
                    p_text.clear(); p_runs.clear();
                    p_prefix.clear(); auto_num = 0;
                    in_r = false;
                }
                b"ph" if in_sp => {
                    cur_has_ph = true;
                    if let Some(t) = attr_str(e, b"type") {
                        cur_ph_type = t.trim().to_string();
                    }
                    if let Some(i) = attr_str(e, b"idx") {
                        cur_ph_idx = i.trim().to_string();
                    }
                }
                b"pic" => {
                    in_pic = true;
                    cur_x = 0.0; cur_y = 0.0; cur_w = 0.0; cur_h = 0.0;
                    cur_rid.clear();
                }
                b"spPr" => in_sppr = true,
                b"grpSp" => grp_stack.push([0.0; 8]),
                b"grpSpPr" => in_grpsppr = true,
                b"chOff" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[4] = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        g[5] = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"chExt" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[6] = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        g[7] = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"off" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[0] = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        g[1] = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"ext" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[2] = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        g[3] = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"graphicFrame" => {
                    in_gframe = true;
                    gf_x = 0.0; gf_y = 0.0; gf_w = 0.0; gf_h = 0.0;
                    gf_rid.clear();
                }
                b"relIds" if in_gframe => {
                    if let Some(id) = attr_str(e, b"dm") {
                        gf_rid = id;
                    }
                }
                b"chart" if in_gframe => {
                    if let Some(id) = attr_str(e, b"id") {
                        gf_rid = id;
                    }
                }
                b"off" if in_gframe && !in_sppr && !in_grpsppr => {
                    gf_x = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                    gf_y = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"ext" if in_gframe && !in_sppr && !in_grpsppr => {
                    gf_w = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                    gf_h = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"solidFill" => in_solid = true,
                b"p" if in_sp || in_tc => {
                    in_p = true;
                    p_text.clear();
                    p_runs.clear();
                    p_prefix.clear();
                }
                b"r" if in_p => {
                    in_r = true;
                    r_font.clear();
                    r_size = 0.0;
                    r_color.clear();
                    r_bold = false;
                    r_italic = false;
                    r_underline = false;
                    r_text.clear();
                }
                b"buAutoNum" if in_p => {
                    let start = attr_f64(e, b"startAt").map(|n| n as u32).unwrap_or(1);
                    if auto_num == 0 {
                        auto_num = start;
                    } else {
                        auto_num += 1;
                    }
                    p_prefix = format!("{auto_num}. ");
                }
                b"buChar" if in_p => {
                    if let Some(ch) = attr_str(e, b"char") {
                        let c = ch.trim();
                        if !c.is_empty() {
                            p_prefix = format!("{c} ");
                        }
                    }
                }
                b"bodyPr" if in_sp => {
                    if attr_str(e, b"wrap").as_deref() == Some("none") {
                        cur_no_wrap = true;
                    }
                }
                b"spcPct" if in_p => {
                    if cur_line_spacing == 0.0 {
                        if let Some(v) = attr_f64(e, b"val") {
                            let ratio = v / 100_000.0;
                            if (0.5..=3.0).contains(&ratio) {
                                cur_line_spacing = ratio;
                            }
                        }
                    }
                }
                b"normAutofit" if in_sp => {
                    if let Some(fs) = attr_f64(e, b"fontScale") {
                        let ratio = fs / 100_000.0;
                        if (0.25..=1.0).contains(&ratio) {
                            cur_font_scale = ratio;
                        }
                    }
                }
                b"br" if in_p => p_text.push('\n'),
                b"pPr" if in_p => {
                    if let Some(a) = attr_str(e, b"algn") {
                        cur_align = align_from_ooxml(&a);
                        cur_align_explicit = true;
                    }
                }
                b"rPr" if in_p => {
                    in_rpr = true;
                    if let Some(sz) = attr_f64(e, b"sz") {
                        let px = (sz / 100.0) * (96.0 / 72.0);
                        if cur_font == 0.0 {
                            cur_font = px;
                        }
                        if in_r {
                            r_size = px;
                        }
                    }
                    if attr_str(e, b"b").as_deref() == Some("1") {
                        cur_bold = true;
                        if in_r { r_bold = true; }
                    }
                    if in_r {
                        if attr_str(e, b"i").as_deref() == Some("1") {
                            r_italic = true;
                        }
                        if attr_str(e, b"u").is_some_and(|u| u != "none") {
                            r_underline = true;
                        }
                    }
                }
                b"latin" if in_rpr => {
                    if let Some(raw_tf) = attr_str(e, b"typeface") {
                        let tf = resolve_theme_font(&raw_tf, theme_colors);
                        if !tf.is_empty() {
                            if cur_font_family.is_empty() {
                                cur_font_family = tf.clone();
                            }
                            if in_r {
                                r_font = tf;
                            }
                        }
                    }
                }
                b"t" if in_p || in_tc => in_t = true,
                b"off" if in_sppr => {
                    cur_x = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                    cur_y = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"ext" if in_sppr => {
                    cur_w = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                    cur_h = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"chOff" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[4] = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        g[5] = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"chExt" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[6] = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        g[7] = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"off" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[0] = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        g[1] = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"ext" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[2] = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        g[3] = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"prstGeom" if in_sppr => {
                    if let Some(prst) = attr_str(e, b"prst") {
                        cur_shape = prst;
                    }
                }
                b"srgbClr" if in_solid => {
                    if let Some(hex) = hex_from_srgb_attr(e) {
                        if in_bg && bg_color.is_empty() {
                            bg_color = hex;
                        } else if in_rpr {
                            if cur_color.is_empty() {
                                cur_color = hex.clone();
                            }
                            if in_r {
                                r_color = hex;
                            }
                        } else if in_sppr && cur_fill.is_empty() {
                            cur_fill = hex;
                        }
                    }
                }
                b"schemeClr" if in_solid => {
                    if let Some(name) = attr_str(e, b"val") {
                        if let Some(hex) = theme_colors.get(&name.to_ascii_lowercase()).cloned() {
                            if in_bg && bg_color.is_empty() {
                                bg_color = hex;
                            } else if in_rpr {
                                if cur_color.is_empty() {
                                    cur_color = hex.clone();
                                }
                                if in_r {
                                    r_color = hex;
                                }
                            } else if in_sppr && cur_fill.is_empty() {
                                cur_fill = hex;
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                b"ph" if in_sp => {
                    cur_has_ph = true;
                    if let Some(t) = attr_str(e, b"type") {
                        cur_ph_type = t.trim().to_string();
                    }
                    if let Some(i) = attr_str(e, b"idx") {
                        cur_ph_idx = i.trim().to_string();
                    }
                }
                b"off" if in_gframe && !in_sppr && !in_grpsppr => {
                    gf_x = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                    gf_y = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"ext" if in_gframe && !in_sppr && !in_grpsppr => {
                    gf_w = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                    gf_h = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"relIds" if in_gframe => {
                    if let Some(id) = attr_str(e, b"dm") {
                        gf_rid = id;
                    }
                }
                b"chart" if in_gframe => {
                    if let Some(id) = attr_str(e, b"id") {
                        gf_rid = id;
                    }
                }
                b"off" if in_sppr => {
                    cur_x = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                    cur_y = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"ext" if in_sppr => {
                    cur_w = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                    cur_h = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                }
                b"chOff" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[4] = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        g[5] = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"chExt" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[6] = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        g[7] = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"off" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[0] = attr_f64(e, b"x").unwrap_or(0.0) / EMU_PER_PX;
                        g[1] = attr_f64(e, b"y").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"ext" if in_grpsppr => {
                    if let Some(g) = grp_stack.last_mut() {
                        g[2] = attr_f64(e, b"cx").unwrap_or(0.0) / EMU_PER_PX;
                        g[3] = attr_f64(e, b"cy").unwrap_or(0.0) / EMU_PER_PX;
                    }
                }
                b"prstGeom" if in_sppr => {
                    if let Some(prst) = attr_str(e, b"prst") {
                        cur_shape = prst;
                    }
                }
                b"srgbClr" if in_solid => {
                    if let Some(hex) = hex_from_srgb_attr(e) {
                        if in_bg && bg_color.is_empty() {
                            bg_color = hex;
                        } else if in_rpr {
                            if cur_color.is_empty() {
                                cur_color = hex.clone();
                            }
                            if in_r {
                                r_color = hex;
                            }
                        } else if in_sppr && cur_fill.is_empty() {
                            cur_fill = hex;
                        }
                    }
                }
                b"schemeClr" if in_solid => {
                    if let Some(name) = attr_str(e, b"val") {
                        if let Some(hex) = theme_colors.get(&name.to_ascii_lowercase()).cloned() {
                            if in_bg && bg_color.is_empty() {
                                bg_color = hex;
                            } else if in_rpr {
                                if cur_color.is_empty() {
                                    cur_color = hex.clone();
                                }
                                if in_r {
                                    r_color = hex;
                                }
                            } else if in_sppr && cur_fill.is_empty() {
                                cur_fill = hex;
                            }
                        }
                    }
                }
                b"pPr" if in_p => {
                    if let Some(a) = attr_str(e, b"algn") {
                        cur_align = align_from_ooxml(&a);
                        cur_align_explicit = true;
                    }
                }
                b"rPr" if in_p => {
                    if cur_font == 0.0 {
                        if let Some(sz) = attr_f64(e, b"sz") {
                            cur_font = (sz / 100.0) * (96.0 / 72.0);
                        }
                    }
                    if attr_str(e, b"b").as_deref() == Some("1") {
                        cur_bold = true;
                    }
                }
                b"blip" if in_pic => {
                    if let Some(id) = attr_str(e, b"embed") {
                        cur_rid = id;
                    }
                }
                b"blip" if in_bg => {
                    if let Some(id) = attr_str(e, b"embed") {
                        if let Some(url) = rid_to_url.get(&id) {
                            elements.insert(
                                0,
                                OfficeSlideElement {
                                    kind: "bg_image".to_string(),
                                    x: 0.0,
                                    y: 0.0,
                                    w: 0.0,
                                    h: 0.0,
                                    src: url.clone(),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                }
                b"buAutoNum" if in_p => {
                    let start = attr_f64(e, b"startAt").map(|n| n as u32).unwrap_or(1);
                    if auto_num == 0 {
                        auto_num = start;
                    } else {
                        auto_num += 1;
                    }
                    p_prefix = format!("{auto_num}. ");
                }
                b"buChar" if in_p => {
                    if let Some(ch) = attr_str(e, b"char") {
                        let c = ch.trim();
                        if !c.is_empty() {
                            p_prefix = format!("{c} ");
                        }
                    }
                }
                b"bodyPr" if in_sp => {
                    if attr_str(e, b"wrap").as_deref() == Some("none") {
                        cur_no_wrap = true;
                    }
                }
                b"spcPct" if in_p => {
                    if cur_line_spacing == 0.0 {
                        if let Some(v) = attr_f64(e, b"val") {
                            let ratio = v / 100_000.0;
                            if (0.5..=3.0).contains(&ratio) {
                                cur_line_spacing = ratio;
                            }
                        }
                    }
                }
                b"normAutofit" if in_sp => {
                    if let Some(fs) = attr_f64(e, b"fontScale") {
                        let ratio = fs / 100_000.0;
                        if (0.25..=1.0).contains(&ratio) {
                            cur_font_scale = ratio;
                        }
                    }
                }
                b"br" if in_p => p_text.push('\n'),
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_t => {
                if let Ok(txt) = e.unescape() {
                    p_text.push_str(&txt);
                    if in_r {
                        r_text.push_str(&txt);
                    }
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                b"bg" => in_bg = false,
                b"graphicFrame" if in_gframe => {
                    in_gframe = false;
                    if let Some((kind, special_text)) = specials.get(&gf_rid) {
                        if !special_text.is_empty() && gf_w > 1.0 && gf_h > 1.0 {
                            if elements.len() < MAX_SLIDE_ELEMENTS {
                                elements.push(OfficeSlideElement {
                                    kind: kind.clone(),
                                    x: gf_x,
                                    y: gf_y,
                                    w: gf_w,
                                    h: gf_h,
                                    text: special_text.clone(),
                                    font_size: 14.0,
                                    shape: "roundRect".to_string(),
                                    line_spacing: 1.25,
                                    ..Default::default()
                                });
                            }
                            blocks.push(OfficePreviewBlock {
                                kind: "paragraph".to_string(),
                                text: special_text.clone(),
                                runs: Vec::new(),
                            });
                        }
                    }
                }
                b"tbl" => {
                    in_tbl = false;
                    in_tc = false;
                }
                b"tc" if in_tc => {
                    in_tc = false;
                    if cur_trow.len() < MAX_XLSX_COLS {
                        cur_trow.push(cur_cell.trim().to_string());
                    }
                    cur_cell.clear();
                }
                b"tr" if in_tbl => {
                    in_tc = false;
                    if cur_trow.iter().any(|c| !c.is_empty()) && table_rows.len() < 40 {
                        table_rows.push(cur_trow.clone());
                    }
                    cur_trow.clear();
                }
                b"spPr" => in_sppr = false,
                b"grpSpPr" => in_grpsppr = false,
                b"grpSp" => { grp_stack.pop(); }
                b"solidFill" => in_solid = false,
                b"rPr" => in_rpr = false,
                b"t" => in_t = false,
                b"r" if in_r => {
                    in_r = false;
                    if !r_text.is_empty() && !in_tc {
                        p_runs.push(OfficeTextRun {
                            text: r_text.clone(),
                            font_family: r_font.clone(),
                            font_size: r_size,
                            color: r_color.clone(),
                            bold: r_bold,
                            italic: r_italic,
                            underline: r_underline,
                        });
                    }
                    r_text.clear();
                }
                b"p" if in_p => {
                    in_p = false;
                    in_t = false;
                    in_r = false;
                    let trimmed = p_text.trim();
                    if !trimmed.is_empty() {
                        let line_text = if !in_tc && !p_prefix.is_empty() {
                            format!("{p_prefix}{trimmed}")
                        } else {
                            trimmed.to_string()
                        };
                        if in_tc {
                            if !cur_cell.is_empty() {
                                cur_cell.push('\n');
                            }
                            cur_cell.push_str(trimmed);
                        } else {
                            if !cur_runs.is_empty() {
                                cur_runs.push(OfficeTextRun {
                                    text: "\n".to_string(),
                                    ..Default::default()
                                });
                            }
                            if !p_prefix.is_empty() {
                                let first_r = p_runs.first();
                                cur_runs.push(OfficeTextRun {
                                    text: p_prefix.clone(),
                                    font_family: first_r.map(|r| r.font_family.clone()).unwrap_or_else(|| cur_font_family.clone()),
                                    font_size: first_r.map(|r| r.font_size).filter(|&s| s > 1.0).unwrap_or(cur_font),
                                    color: first_r.map(|r| r.color.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| cur_color.clone()),
                                    bold: first_r.map(|r| r.bold).unwrap_or(false),
                                    ..Default::default()
                                });
                            }
                            cur_runs.append(&mut p_runs);
                            cur_lines.push(line_text.clone());
                            let kind = if blocks.is_empty() { "heading" } else { "paragraph" };
                            blocks.push(OfficePreviewBlock {
                                kind: kind.to_string(),
                                text: line_text,
                                runs: Vec::new(),
                            });
                        }
                    }
                    p_text.clear();
                    p_runs.clear();
                    p_prefix.clear();
                }
                b"sp" if in_sp => {
                    in_sp = false;
                    let (mut tx, mut ty, mut tw, mut th) = (cur_x, cur_y, cur_w, cur_h);
                    for g in grp_stack.iter().rev() {
                        if g[6] > 0.0 && g[7] > 0.0 && g[2] > 0.0 && g[3] > 0.0 {
                            let sx = g[2] / g[6];
                            let sy = g[3] / g[7];
                            tx = g[0] + (tx - g[4]) * sx;
                            ty = g[1] + (ty - g[5]) * sy;
                            tw *= sx;
                            th *= sy;
                        }
                    }
                    let text = cur_lines.join("\n");
                    let shape_kind = shape_kind_from_prst(&cur_shape);
                    if elements.len() < MAX_SLIDE_ELEMENTS && !text.is_empty() {
                        let has_geo = tw > 1.0 && th > 1.0;
                        let base_ph = if cur_has_ph {
                            match_placeholder(layout_phs, &cur_ph_type, &cur_ph_idx)
                        } else {
                            None
                        };
                        let (fx, fy, fw, fh) = if has_geo {
                            (tx, ty, tw, th)
                        } else if let Some(ph) = base_ph {
                            if ph.w > 1.0 && ph.h > 1.0 {
                                (ph.x, ph.y, ph.w, ph.h)
                            } else {
                                fallback_slide_text_rect(slide_w, slide_h, &elements)
                            }
                        } else {
                            fallback_slide_text_rect(slide_w, slide_h, &elements)
                        };
                        let mut final_font = cur_font;
                        let mut final_color = cur_color.clone();
                        let mut final_family = cur_font_family.clone();
                        let mut final_bold = cur_bold;
                        let mut final_align = cur_align.clone();
                        let mut final_no_wrap = cur_no_wrap;
                        let mut final_line_spacing = cur_line_spacing;
                        if let Some(ph) = base_ph {
                            if final_font == 0.0 {
                                final_font = ph.font_size;
                            }
                            if final_color.is_empty() {
                                final_color = ph.color.clone();
                            }
                            if final_family.is_empty() {
                                final_family = ph.font_family.clone();
                            }
                            if !final_bold {
                                final_bold = ph.bold;
                            }
                            if !cur_align_explicit && !ph.align.is_empty() {
                                final_align = ph.align.clone();
                            }
                            if !final_no_wrap {
                                final_no_wrap = ph.no_wrap;
                            }
                            if final_line_spacing == 0.0 {
                                final_line_spacing = ph.line_spacing;
                            }
                        }
                        let mut final_runs = std::mem::take(&mut cur_runs);
                        if cur_font_scale < 0.999 {
                            final_font *= cur_font_scale;
                            for r in &mut final_runs {
                                if r.font_size > 1.0 {
                                    r.font_size *= cur_font_scale;
                                }
                            }
                        }
                        elements.push(OfficeSlideElement {
                            kind: shape_kind.to_string(),
                            x: fx,
                            y: fy,
                            w: fw,
                            h: fh,
                            text,
                            fill: cur_fill.clone(),
                            color: final_color,
                            font_size: final_font,
                            font_family: final_family,
                            bold: final_bold,
                            align: final_align,
                            src: String::new(),
                            shape: cur_shape.clone(),
                            no_wrap: final_no_wrap,
                            line_spacing: final_line_spacing,
                            runs: final_runs,
                        });
                    } else if elements.len() < MAX_SLIDE_ELEMENTS && tw > 1.0 && th > 1.0 {
                        if !cur_fill.is_empty() || matches!(shape_kind, "arrow" | "connector") {
                            elements.push(OfficeSlideElement {
                                kind: shape_kind.to_string(),
                                x: cur_x,
                                y: cur_y,
                                w: cur_w,
                                h: cur_h,
                                text: String::new(),
                                fill: cur_fill.clone(),
                                color: if cur_color.is_empty() { "#000000".to_string() } else { cur_color.clone() },
                                font_size: 0.0,
                                font_family: String::new(),
                                bold: false,
                                align: "left".to_string(),
                                src: String::new(),
                                shape: cur_shape.clone(),
                                no_wrap: false,
                                line_spacing: 0.0,
                                runs: Vec::new(),
                            });
                        }
                    }
                }
                b"pic" if in_pic => {
                    in_pic = false;
                    if elements.len() < MAX_SLIDE_ELEMENTS && cur_w > 1.0 && cur_h > 1.0 {
                        if let Some(src) = rid_to_url.get(&cur_rid) {
                            elements.push(OfficeSlideElement {
                                kind: "image".to_string(),
                                x: cur_x,
                                y: cur_y,
                                w: cur_w,
                                h: cur_h,
                                src: src.clone(),
                                ..Default::default()
                            });
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    (bg_color, elements, blocks, table_rows)
}

fn find_rel_target(
    archive: &mut ZipArchive<File>,
    rels_path: &str,
    base_dir: &str,
    type_substr: &str,
) -> Option<String> {
    let xml = read_zip_text(archive, rels_path).ok()?;
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    let needle = type_substr.to_ascii_lowercase();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == b"Relationship" =>
            {
                let rel_type = attr_str(e, b"Type").unwrap_or_default().to_ascii_lowercase();
                if rel_type.contains(&needle) {
                    if let Some(target) = attr_str(e, b"Target") {
                        return Some(resolve_zip_rel_path(base_dir, &target));
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

fn rels_path_for(xml_path: &str) -> String {
    match xml_path.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{xml_path}.rels"),
    }
}

fn dir_of(xml_path: &str) -> &str {
    xml_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

fn load_layer_backdrop(
    archive: &mut ZipArchive<File>,
    xml_path: &str,
    raw_path: &str,
    theme_colors: &HashMap<String, String>,
    slide_w: f64,
    slide_h: f64,
) -> (String, Vec<OfficeSlideElement>) {
    let Ok(xml) = read_zip_text(archive, xml_path) else {
        return (String::new(), Vec::new());
    };
    let rels_path = rels_path_for(xml_path);
    let base_dir = dir_of(xml_path);
    let (_, _, rid_map) = parse_rels(archive, &rels_path, base_dir, MAX_SLIDE_IMAGES);
    let mut rid_to_url = HashMap::new();
    for (rid, mpath) in rid_map {
        if has_valid_zip_image(archive, &mpath) {
            rid_to_url.insert(rid, office_media_url(raw_path, &mpath));
        }
    }
    let empty_specials: HashMap<String, (String, String)> = HashMap::new();
    let (bg, all_els, _, _) = parse_slide_canvas(
        &xml,
        &rid_to_url,
        theme_colors,
        &empty_specials,
        &[],
        slide_w,
        slide_h,
    );
    // Keep non-text decorative background shapes/logos and template bg images (skip master placeholder text).
    let static_els = all_els
        .into_iter()
        .filter(|el| el.kind == "rect" || el.kind == "image" || el.kind == "bg_image")
        .collect();
    (bg, static_els)
}

fn parse_pptx(path: &Path, raw_path: &str) -> Result<OfficePreviewResponse, (StatusCode, String)> {
    let file = File::open(path).map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot open file: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Not a valid PPTX archive: {e}")))?;

    let (slide_w, slide_h) = parse_slide_size(&mut archive);
    let theme_colors = parse_theme_colors(&mut archive);
    let mut layer_cache: HashMap<String, (String, Vec<OfficeSlideElement>)> = HashMap::new();
    let mut placeholder_cache: HashMap<String, Vec<PlaceholderMetrics>> = HashMap::new();
    let mut master_tx_cache: HashMap<String, HashMap<String, PlaceholderMetrics>> = HashMap::new();

    let mut slide_paths: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if let Some(rest) = name.strip_prefix("ppt/slides/slide") {
                if let Some(num_str) = rest.strip_suffix(".xml") {
                    if let Ok(num) = num_str.parse::<usize>() {
                        slide_paths.push((num, name));
                    }
                }
            }
        }
    }
    slide_paths.sort_by_key(|(n, _)| *n);

    let mut truncated = false;
    if slide_paths.len() > MAX_PPTX_SLIDES {
        truncated = true;
        slide_paths.truncate(MAX_PPTX_SLIDES);
    }

    let mut sections = Vec::new();
    for (num, entry_name) in slide_paths {
        let Ok(xml) = read_zip_text(&mut archive, &entry_name) else {
            continue;
        };
        let rels_path = format!("ppt/slides/_rels/slide{num}.xml.rels");
        let (media_paths, links, rid_map) = parse_rels(
            &mut archive,
            &rels_path,
            "ppt/slides",
            MAX_SLIDE_IMAGES,
        );
        let mut rid_to_url = HashMap::new();
        for (rid, mpath) in rid_map {
            if has_valid_zip_image(&mut archive, &mpath) {
                rid_to_url.insert(rid, office_media_url(raw_path, &mpath));
            }
        }
        let images: Vec<String> = media_paths
            .iter()
            .filter(|p| has_valid_zip_image(&mut archive, p))
            .map(|p| office_media_url(raw_path, p))
            .collect();

        // Inherit background + static logos/bars from slideLayout -> slideMaster.
        let mut inherited_bg = String::new();
        let mut inherited_els: Vec<OfficeSlideElement> = Vec::new();
        let mut layout_phs: Vec<PlaceholderMetrics> = Vec::new();
        if let Some(layout_path) = find_rel_target(&mut archive, &rels_path, "ppt/slides", "slidelayout") {
            let layout_rels = rels_path_for(&layout_path);
            let layout_dir = dir_of(&layout_path).to_string();
            let mut master_phs: Vec<PlaceholderMetrics> = Vec::new();
            let mut master_tx: HashMap<String, PlaceholderMetrics> = HashMap::new();
            if let Some(master_path) = find_rel_target(&mut archive, &layout_rels, &layout_dir, "slidemaster") {
                if !layer_cache.contains_key(&master_path) {
                    let loaded = load_layer_backdrop(
                        &mut archive,
                        &master_path,
                        raw_path,
                        &theme_colors,
                        slide_w,
                        slide_h,
                    );
                    layer_cache.insert(master_path.clone(), loaded);
                }
                if let Some((mbg, mels)) = layer_cache.get(&master_path) {
                    if inherited_bg.is_empty() && !mbg.is_empty() {
                        inherited_bg = mbg.clone();
                    }
                    inherited_els.extend(mels.iter().cloned());
                }
                if !placeholder_cache.contains_key(&master_path) {
                    let (phs, styles) = load_master_placeholders(&mut archive, &master_path, &theme_colors);
                    placeholder_cache.insert(master_path.clone(), phs);
                    master_tx_cache.insert(master_path.clone(), styles);
                }
                master_phs = placeholder_cache.get(&master_path).cloned().unwrap_or_default();
                master_tx = master_tx_cache.get(&master_path).cloned().unwrap_or_default();
            }
            if !layer_cache.contains_key(&layout_path) {
                let loaded = load_layer_backdrop(
                    &mut archive,
                    &layout_path,
                    raw_path,
                    &theme_colors,
                    slide_w,
                    slide_h,
                );
                layer_cache.insert(layout_path.clone(), loaded);
            }
            if let Some((lbg, lels)) = layer_cache.get(&layout_path) {
                if !lbg.is_empty() {
                    inherited_bg = lbg.clone();
                }
                inherited_els.extend(lels.iter().cloned());
            }
            if !placeholder_cache.contains_key(&layout_path) {
                let phs = load_layout_placeholders(
                    &mut archive,
                    &layout_path,
                    &master_phs,
                    &master_tx,
                    &theme_colors,
                );
                placeholder_cache.insert(layout_path.clone(), phs);
            }
            layout_phs = placeholder_cache.get(&layout_path).cloned().unwrap_or_default();
        }

        let specials = collect_slide_specials(&mut archive, &rels_path, "ppt/slides");
        let (mut bg_color, mut elements, blocks, rows) = parse_slide_canvas(
            &xml,
            &rid_to_url,
            &theme_colors,
            &specials,
            &layout_phs,
            slide_w,
            slide_h,
        );
        if bg_color.is_empty() {
            bg_color = inherited_bg;
        }
        if !inherited_els.is_empty() {
            let mut merged = inherited_els;
            merged.append(&mut elements);
            if merged.len() > MAX_SLIDE_ELEMENTS {
                merged.truncate(MAX_SLIDE_ELEMENTS);
            }
            elements = merged;
        }
        sections.push(OfficePreviewSection {
            title: format!("Slide {num}"),
            blocks,
            rows,
            images,
            links,
            bg_color,
            elements,
        });
    }

    Ok(OfficePreviewResponse {
        kind: "pptx".to_string(),
        sections,
        truncated,
        slide_w,
        slide_h,
    })
}

/// `GET /api/fs/office-preview?path=...`: extracts structured preview for DOCX/XLSX/PPTX.
pub async fn fs_office_preview(Query(q): Query<FsOfficeQuery>) -> Response {
    let raw_path = q.path.clone();
    let path = match validate_fs_path(&q.path) {
        Ok(p) => p,
        Err(st) => return json_error(st, "Invalid path"),
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let res = tokio::task::spawn_blocking(move || match ext.as_str() {
        "docx" => parse_docx(&path, &raw_path),
        "xlsx" => parse_xlsx(&path),
        "pptx" => parse_pptx(&path, &raw_path),
        _ => Err((
            StatusCode::BAD_REQUEST,
            "Only .docx, .xlsx, and .pptx are supported for inline preview".to_string(),
        )),
    })
    .await;

    match res {
        Ok(Ok(payload)) => Json(payload).into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Office preview worker failed"),
    }
}

/// `GET /api/fs/office-media?path=...&entry=...`: serves one embedded image from DOCX/PPTX as binary.
pub async fn fs_office_media(Query(q): Query<FsOfficeMediaQuery>) -> Response {
    if !is_safe_office_media_entry(&q.entry) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid media entry");
    }
    let path = match validate_fs_path(&q.path) {
        Ok(p) => p,
        Err(st) => return json_error(st, "Invalid path"),
    };
    let entry_name = q.entry;
    let res = tokio::task::spawn_blocking(move || -> Result<(&'static str, Vec<u8>), (StatusCode, String)> {
        let mime = image_mime_for_path(&entry_name)
            .ok_or_else(|| (StatusCode::BAD_REQUEST, "Unsupported image type".to_string()))?;
        let file = File::open(&path)
            .map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot open file: {e}")))?;
        let mut archive = ZipArchive::new(file)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("Invalid Office archive: {e}")))?;
        let entry = archive
            .by_name(&entry_name)
            .map_err(|_| (StatusCode::NOT_FOUND, "Embedded image not found".to_string()))?;
        if entry.size() == 0 || entry.size() > MAX_IMAGE_BYTES {
            return Err((StatusCode::PAYLOAD_TOO_LARGE, "Embedded image exceeds size cap".to_string()));
        }
        let mut buf = Vec::new();
        entry
            .take(MAX_IMAGE_BYTES)
            .read_to_end(&mut buf)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed reading image: {e}")))?;
        Ok((mime, buf))
    })
    .await;

    match res {
        Ok(Ok((mime, bytes))) => (
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "private, max-age=300"),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err((st, msg))) => json_error(st, &msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Office media worker failed"),
    }
}
