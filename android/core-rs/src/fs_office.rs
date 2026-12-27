//! Bounded, read-only Office document preview extractor for DOCX, XLSX, and PPTX.
//! Extracts text, tables, embedded raster images (logos/photos), and external hyperlinks.
//! Reuses existing `zip` + `quick-xml` + `base64` crates with zero new dependencies.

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
const MAX_SLIDE_IMAGES: usize = 8;
const MAX_LINKS_PER_SECTION: usize = 24;
const MAX_XLSX_SHEETS: usize = 10;
const MAX_XLSX_ROWS: usize = 200;
const MAX_XLSX_COLS: usize = 40;
const MAX_PPTX_SLIDES: usize = 120;

#[derive(Debug, Deserialize)]
pub struct FsOfficeQuery {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct FsOfficeMediaQuery {
    pub path: String,
    pub entry: String,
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

fn is_safe_office_media_entry(entry: &str) -> bool {
    !entry.contains("..")
        && (entry.starts_with("word/media/") || entry.starts_with("ppt/media/"))
        && image_mime_for_path(entry).is_some()
}

#[derive(Debug, Clone, Serialize)]
pub struct OfficePreviewBlock {
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfficePreviewSection {
    pub title: String,
    pub blocks: Vec<OfficePreviewBlock>,
    pub rows: Vec<Vec<String>>,
    pub images: Vec<String>,
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfficePreviewResponse {
    pub kind: String,
    pub sections: Vec<OfficePreviewSection>,
    pub truncated: bool,
}

fn local_name(raw: &[u8]) -> &[u8] {
    raw.rsplit(|b| *b == b':').next().unwrap_or(raw)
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

fn resolve_zip_rel_path(base_dir: &str, target: &str) -> String {
    let clean = target.replace('\\', "/");
    if let Some(stripped) = clean.strip_prefix('/') {
        return stripped.to_string();
    }
    let mut parts: Vec<&str> = base_dir
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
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

/// Parses an OOXML `.rels` file and returns `(media_paths, external_links)`.
fn parse_rels(
    archive: &mut ZipArchive<File>,
    rels_path: &str,
    base_dir: &str,
    max_images: usize,
) -> (Vec<String>, Vec<String>) {
    let Ok(xml) = read_zip_text(archive, rels_path) else {
        return (Vec::new(), Vec::new());
    };
    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    let mut media_paths = Vec::new();
    let mut links = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == b"Relationship" =>
            {
                let mut rel_type = String::new();
                let mut target = String::new();
                let mut target_mode = String::new();
                for attr in e.attributes().flatten() {
                    match local_name(attr.key.as_ref()) {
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
                    && (rt_low.contains("hyperlink") || target.starts_with("http://") || target.starts_with("https://"))
                {
                    let trimmed = target.trim();
                    if (trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.starts_with("mailto:"))
                        && !links.contains(&trimmed.to_string())
                        && links.len() < MAX_LINKS_PER_SECTION
                    {
                        links.push(trimmed.to_string());
                    }
                } else if rt_low.contains("/image") && media_paths.len() < max_images {
                    let resolved = resolve_zip_rel_path(base_dir, &target);
                    if !media_paths.contains(&resolved) {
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

    (media_paths, links)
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

    let mut in_table = false;
    let mut cur_row: Vec<String> = Vec::new();
    let mut in_cell = false;
    let mut cell_text = String::new();

    let mut in_p = false;
    let mut p_text = String::new();
    let mut p_kind = "paragraph";
    let mut in_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                b"tbl" => in_table = true,
                b"tr" if in_table => cur_row.clear(),
                b"tc" if in_table => {
                    in_cell = true;
                    cell_text.clear();
                }
                b"p" => {
                    in_p = true;
                    p_text.clear();
                    p_kind = "paragraph";
                }
                b"numPr" if in_p && !in_table => p_kind = "list",
                b"t" if in_p => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match local_name(e.name().as_ref()) {
                b"pStyle" if in_p && !in_table => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            if let Ok(v) = attr.unescape_value() {
                                let vl = v.to_ascii_lowercase();
                                if vl.contains("heading") || vl.contains("title") {
                                    p_kind = "heading";
                                }
                            }
                        }
                    }
                }
                b"numPr" if in_p && !in_table => p_kind = "list",
                b"tab" if in_p => p_text.push(' '),
                b"br" if in_p => p_text.push('\n'),
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_t => {
                if let Ok(txt) = e.unescape() {
                    p_text.push_str(&txt);
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                b"t" => in_t = false,
                b"p" => {
                    in_p = false;
                    in_t = false;
                    let trimmed = p_text.trim();
                    if !trimmed.is_empty() {
                        if in_cell {
                            if !cell_text.is_empty() {
                                cell_text.push('\n');
                            }
                            cell_text.push_str(trimmed);
                        } else if blocks.len() < MAX_DOCX_BLOCKS {
                            blocks.push(OfficePreviewBlock {
                                kind: p_kind.to_string(),
                                text: trimmed.to_string(),
                            });
                        } else {
                            truncated = true;
                        }
                    }
                    p_text.clear();
                }
                b"tc" if in_table => {
                    in_cell = false;
                    if cur_row.len() < MAX_XLSX_COLS {
                        cur_row.push(cell_text.trim().to_string());
                    }
                    cell_text.clear();
                }
                b"tr" if in_table => {
                    if !cur_row.is_empty() && table_rows.len() < MAX_XLSX_ROWS {
                        table_rows.push(cur_row.clone());
                    } else if table_rows.len() >= MAX_XLSX_ROWS {
                        truncated = true;
                    }
                    cur_row.clear();
                }
                b"tbl" => in_table = false,
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let (mut media_paths, links) = parse_rels(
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

    Ok(OfficePreviewResponse {
        kind: "docx".to_string(),
        sections: vec![OfficePreviewSection {
            title: "Document".to_string(),
            blocks,
            rows: table_rows,
            images,
            links,
        }],
        truncated,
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
                for attr in e.attributes().flatten() {
                    if local_name(attr.key.as_ref()) == b"name" {
                        if let Ok(v) = attr.unescape_value() {
                            names.push(v.into_owned());
                        }
                    }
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
                        c_type.clear();
                        c_col = None;
                        c_val.clear();
                        for attr in e.attributes().flatten() {
                            match local_name(attr.key.as_ref()) {
                                b"t" => {
                                    if let Ok(v) = attr.unescape_value() {
                                        c_type = v.into_owned();
                                    }
                                }
                                b"r" => {
                                    if let Ok(v) = attr.unescape_value() {
                                        c_col = col_letters_to_index(&v);
                                    }
                                }
                                _ => {}
                            }
                        }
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
            blocks: Vec::new(),
            rows,
            images: Vec::new(),
            links: Vec::new(),
        });
    }

    Ok(OfficePreviewResponse {
        kind: "xlsx".to_string(),
        sections,
        truncated,
    })
}

fn parse_pptx(path: &Path, raw_path: &str) -> Result<OfficePreviewResponse, (StatusCode, String)> {
    let file = File::open(path).map_err(|e| (StatusCode::NOT_FOUND, format!("Cannot open file: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Not a valid PPTX archive: {e}")))?;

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
        let mut reader = Reader::from_str(&xml);
        let mut buf = Vec::new();
        let mut blocks: Vec<OfficePreviewBlock> = Vec::new();
        let mut in_p = false;
        let mut in_t = false;
        let mut p_text = String::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                    b"p" => {
                        in_p = true;
                        p_text.clear();
                    }
                    b"t" if in_p => in_t = true,
                    _ => {}
                },
                Ok(Event::Text(ref e)) if in_t => {
                    if let Ok(txt) = e.unescape() {
                        p_text.push_str(&txt);
                    }
                }
                Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                    b"t" => in_t = false,
                    b"p" => {
                        in_p = false;
                        in_t = false;
                        let trimmed = p_text.trim();
                        if !trimmed.is_empty() {
                            let kind = if blocks.is_empty() { "heading" } else { "paragraph" };
                            blocks.push(OfficePreviewBlock {
                                kind: kind.to_string(),
                                text: trimmed.to_string(),
                            });
                        }
                        p_text.clear();
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
        let rels_path = format!("ppt/slides/_rels/slide{num}.xml.rels");
        let (media_paths, links) = parse_rels(
            &mut archive,
            &rels_path,
            "ppt/slides",
            MAX_SLIDE_IMAGES,
        );
        let images: Vec<String> = media_paths
            .iter()
            .filter(|p| has_valid_zip_image(&mut archive, p))
            .map(|p| office_media_url(raw_path, p))
            .collect();

        sections.push(OfficePreviewSection {
            title: format!("Slide {num}"),
            blocks,
            rows: Vec::new(),
            images,
            links,
        });
    }

    Ok(OfficePreviewResponse {
        kind: "pptx".to_string(),
        sections,
        truncated,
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
