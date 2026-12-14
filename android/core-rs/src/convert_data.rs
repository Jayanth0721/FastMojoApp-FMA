//! Pure-Rust structured data, subtitle, archive, and batch-ZIP conversion engines.
//! All temporary staging files live strictly inside `config_home` (never `std::env::temp_dir()`).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bzip2::read::BzDecoder;
use bzip2::write::BzEncoder;
use bzip2::Compression as BzCompression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression as GzCompression;
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::Reader as XmlReader;
use serde_json::{Map, Number, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::system::config_temp_path;
use crate::vault::escape_html;

pub const DATA_EXTENSIONS: &[&str] = &[
    "csv", "xlsx", "json", "jsonl", "ndjson", "yaml", "yml", "toml", "xml",
];
pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "vtt", "ass", "ssa", "smi", "sami", "lrc"];
pub const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "tar", "tar.gz", "tgz", "tar.bz2", "tbz2", "tar.xz", "txz", "7z", "rar",
];
pub const ARCHIVE_WRITE_TARGETS: &[&str] = &["zip", "tar.gz", "tar.bz2", "tar.xz", "tar"];

pub const MAX_ARCHIVE_ENTRIES: usize = 2_000;
pub const MAX_ARCHIVE_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_ARCHIVE_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
const MAX_XLSX_COLS: usize = 16_384;
const MAX_XLSX_XML_BYTES: u64 = 128 * 1024 * 1024;
const CLI_ARCHIVE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_XML_DEPTH: usize = 128;

static ARCHIVE_STAGE_SEQ: AtomicU64 = AtomicU64::new(1);
static BATCH_ZIP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create_in(config_home: &Path, prefix: &str) -> Result<Self, String> {
        fs::create_dir_all(config_home)
            .map_err(|e| format!("Failed creating workspace temp root: {e}"))?;
        let seq = ARCHIVE_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = config_home.join(format!(".{prefix}_{}_{}", std::process::id(), seq));
        fs::create_dir_all(&path)
            .map_err(|e| format!("Failed creating temp staging dir: {e}"))?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct BoundedWriter<W> {
    inner: W,
    written: u64,
    limit: u64,
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self.written.saturating_add(buf.len() as u64);
        if next > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Archive exceeds maximum allowed decompressed size (100 MiB)",
            ));
        }
        let n = self.inner.write(buf)?;
        self.written = self.written.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Validates an archive member path, rejecting empty strings, null bytes, leading slashes,
/// Windows drive prefixes, and parent traversal (`..`).
pub fn validate_archive_entry_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("Unsafe archive entry path (empty or null byte)".to_string());
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("Unsafe absolute archive entry path: {raw}"));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.contains(':') && out.as_os_str().is_empty() {
                    return Err(format!("Unsafe archive entry path: {raw}"));
                }
                out.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Unsafe archive entry path: {raw}"));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(format!("Unsafe archive entry path: {raw}"));
    }
    Ok(out)
}

fn fast_deflate_opts() -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

// =============================================================================
// Structured Data Conversions (CSV, XLSX, JSON, JSONL, YAML, TOML, XML, HTML)
// =============================================================================

fn push_xml_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
}

fn push_col_letters(out: &mut String, mut col_idx: usize) {
    let mut tmp = [0u8; 16];
    let mut len = 0usize;
    loop {
        tmp[len] = b'A' + (col_idx % 26) as u8;
        len += 1;
        if col_idx < 26 {
            break;
        }
        col_idx = col_idx / 26 - 1;
    }
    for i in (0..len).rev() {
        out.push(tmp[i] as char);
    }
}

fn push_usize_ascii(out: &mut String, mut n: usize) {
    let mut tmp = [0u8; 20];
    let mut len = 0usize;
    if n == 0 {
        out.push('0');
        return;
    }
    while n > 0 {
        tmp[len] = b'0' + (n % 10) as u8;
        n /= 10;
        len += 1;
    }
    for i in (0..len).rev() {
        out.push(tmp[i] as char);
    }
}

fn parse_cell_ref_col(cell_ref: &str) -> Result<Option<usize>, String> {
    let mut col = 0usize;
    let mut saw_letter = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            saw_letter = true;
            let val = (b.to_ascii_uppercase() - b'A') as usize + 1;
            col = col
                .checked_mul(26)
                .and_then(|c| c.checked_add(val))
                .ok_or_else(|| format!("XLSX cell reference overflows column limit: {cell_ref}"))?;
            if col > MAX_XLSX_COLS {
                return Err(format!(
                    "XLSX cell reference '{cell_ref}' exceeds column limit ({MAX_XLSX_COLS})"
                ));
            }
        } else {
            break;
        }
    }
    if saw_letter {
        Ok(Some(col - 1))
    } else {
        Ok(None)
    }
}

fn write_xlsx_cell_str(xml: &mut String, row_num: usize, col_idx: usize, val: &str) {
    xml.push_str("<c r=\"");
    push_col_letters(xml, col_idx);
    push_usize_ascii(xml, row_num);
    if !val.is_empty() {
        if val == "true" || val == "false" {
            xml.push_str("\" t=\"b\"><v>");
            xml.push(if val == "true" { '1' } else { '0' });
            xml.push_str("</v></c>");
            return;
        }
        if is_clean_number_str(val) {
            xml.push_str("\"><v>");
            xml.push_str(val);
            xml.push_str("</v></c>");
            return;
        }
    }
    xml.push_str("\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
    push_xml_escaped(xml, val);
    xml.push_str("</t></is></c>");
}

fn write_xlsx_cell_value(xml: &mut String, row_num: usize, col_idx: usize, val: &Value) {
    xml.push_str("<c r=\"");
    push_col_letters(xml, col_idx);
    push_usize_ascii(xml, row_num);
    match val {
        Value::Null => xml.push_str("\" t=\"inlineStr\"><is><t></t></is></c>"),
        Value::Bool(b) => {
            xml.push_str("\" t=\"b\"><v>");
            xml.push(if *b { '1' } else { '0' });
            xml.push_str("</v></c>");
        }
        Value::Number(n) => {
            xml.push_str("\"><v>");
            xml.push_str(&n.to_string());
            xml.push_str("</v></c>");
        }
        Value::String(s) => {
            xml.push_str("\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
            push_xml_escaped(xml, s);
            xml.push_str("</t></is></c>");
        }
        Value::Array(_) | Value::Object(_) => {
            let serialized = serde_json::to_string(val).unwrap_or_default();
            xml.push_str("\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
            push_xml_escaped(xml, &serialized);
            xml.push_str("</t></is></c>");
        }
    }
}

fn is_clean_number_str(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 24 {
        return false;
    }
    let body = if bytes[0] == b'-' { &bytes[1..] } else { bytes };
    if body.is_empty() {
        return false;
    }
    // Preserve leading-zero identifiers like "007" as strings.
    if body.len() > 1 && body[0] == b'0' && body[1].is_ascii_digit() {
        return false;
    }
    if s.contains('.') {
        s.parse::<f64>().map(|v| v.is_finite()).unwrap_or(false)
    } else {
        body.iter().all(u8::is_ascii_digit) && s.parse::<i64>().is_ok()
    }
}

fn open_xlsx_sheet_writer(
    out_path: &Path,
) -> Result<ZipWriter<BufWriter<File>>, String> {
    const CONTENT_TYPES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;
    const ROOT_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
    const WORKBOOK: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
    const WORKBOOK_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;

    let file = File::create(out_path).map_err(|e| format!("Failed creating XLSX file: {e}"))?;
    let mut zw = ZipWriter::new(BufWriter::with_capacity(65_536, file));
    let opts = fast_deflate_opts();

    for (name, bytes) in [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS),
        ("xl/workbook.xml", WORKBOOK),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
    ] {
        zw.start_file(name, opts)
            .map_err(|e| format!("Failed writing XLSX entry {name}: {e}"))?;
        zw.write_all(bytes)
            .map_err(|e| format!("Failed writing XLSX payload {name}: {e}"))?;
    }
    zw.start_file("xl/worksheets/sheet1.xml", opts)
        .map_err(|e| format!("Failed starting XLSX worksheet: {e}"))?;
    Ok(zw)
}

fn write_xlsx_chunk<W: Write>(zw: &mut W, chunk: &[u8], written: &mut u64) -> Result<(), String> {
    let next = written.saturating_add(chunk.len() as u64);
    if next > MAX_XLSX_XML_BYTES {
        return Err("XLSX worksheet exceeds maximum size limit (128 MiB)".to_string());
    }
    zw.write_all(chunk)
        .map_err(|e| format!("Failed streaming XLSX worksheet: {e}"))?;
    *written = next;
    Ok(())
}

/// Streaming fast path for CSV -> XLSX (constant memory, 10k rows << 2000 ms).
pub fn convert_csv_to_xlsx(content: &[u8], out_path: &Path) -> Result<(), String> {
    let text = String::from_utf8_lossy(content);
    let trimmed = strip_bom(&text);
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(trimmed.as_bytes());

    let mut zw = open_xlsx_sheet_writer(out_path)?;
    let mut written = 0u64;
    let header = b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
                   <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>";
    write_xlsx_chunk(&mut zw, header, &mut written)?;

    let mut row_buf = String::with_capacity(4_096);
    let mut record = csv::StringRecord::new();
    let mut row_num = 0usize;
    while rdr
        .read_record(&mut record)
        .map_err(|e| format!("Invalid CSV payload: {e}"))?
    {
        if record.len() > MAX_XLSX_COLS {
            return Err(format!("CSV row exceeds XLSX column limit ({MAX_XLSX_COLS})"));
        }
        row_num += 1;
        row_buf.clear();
        row_buf.push_str("<row r=\"");
        push_usize_ascii(&mut row_buf, row_num);
        row_buf.push_str("\">");
        for (col_idx, field) in record.iter().enumerate() {
            write_xlsx_cell_str(&mut row_buf, row_num, col_idx, field);
        }
        row_buf.push_str("</row>");
        write_xlsx_chunk(&mut zw, row_buf.as_bytes(), &mut written)?;
    }
    write_xlsx_chunk(&mut zw, b"</sheetData></worksheet>", &mut written)?;
    zw.finish()
        .map_err(|e| format!("Failed finalizing XLSX archive: {e}"))?;
    Ok(())
}

fn write_xlsx_from_rows(headers: &[String], rows: &[Vec<Value>], out_path: &Path) -> Result<(), String> {
    if headers.len() > MAX_XLSX_COLS {
        return Err(format!("Spreadsheet exceeds XLSX column limit ({MAX_XLSX_COLS})"));
    }
    let mut zw = open_xlsx_sheet_writer(out_path)?;
    let mut written = 0u64;
    let header = b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
                   <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>";
    write_xlsx_chunk(&mut zw, header, &mut written)?;

    let mut row_buf = String::with_capacity(4_096);
    row_buf.push_str("<row r=\"1\">");
    for (col_idx, h) in headers.iter().enumerate() {
        row_buf.push_str("<c r=\"");
        push_col_letters(&mut row_buf, col_idx);
        row_buf.push_str("1\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
        push_xml_escaped(&mut row_buf, h);
        row_buf.push_str("</t></is></c>");
    }
    row_buf.push_str("</row>");
    write_xlsx_chunk(&mut zw, row_buf.as_bytes(), &mut written)?;

    for (r_idx, row) in rows.iter().enumerate() {
        if row.len() > MAX_XLSX_COLS {
            return Err(format!("Spreadsheet row exceeds XLSX column limit ({MAX_XLSX_COLS})"));
        }
        let row_num = r_idx + 2;
        row_buf.clear();
        row_buf.push_str("<row r=\"");
        push_usize_ascii(&mut row_buf, row_num);
        row_buf.push_str("\">");
        for (col_idx, val) in row.iter().enumerate() {
            write_xlsx_cell_value(&mut row_buf, row_num, col_idx, val);
        }
        row_buf.push_str("</row>");
        write_xlsx_chunk(&mut zw, row_buf.as_bytes(), &mut written)?;
    }
    write_xlsx_chunk(&mut zw, b"</sheetData></worksheet>", &mut written)?;
    zw.finish()
        .map_err(|e| format!("Failed finalizing XLSX archive: {e}"))?;
    Ok(())
}

fn xml_unescape_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            let mut entity = String::new();
            for nc in chars.by_ref() {
                if nc == ';' {
                    break;
                }
                entity.push(nc);
                if entity.len() > 10 {
                    break;
                }
            }
            match entity.as_str() {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                "nbsp" => out.push(' '),
                s if s.starts_with("#x") || s.starts_with("#X") => {
                    if let Some(c) = u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32) {
                        out.push(c);
                    }
                }
                s if s.starts_with('#') => {
                    if let Some(c) = s[1..].parse::<u32>().ok().and_then(char::from_u32) {
                        out.push(c);
                    }
                }
                other => {
                    out.push('&');
                    out.push_str(other);
                    out.push(';');
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn local_name_bytes(name: &[u8]) -> &[u8] {
    name.rsplit(|&b| b == b':').next().unwrap_or(name)
}

fn read_zip_entry_bounded<R: Read + io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    budget: &mut u64,
) -> Result<Vec<u8>, String> {
    let entry = archive
        .by_name(name)
        .map_err(|e| format!("Failed reading ZIP entry '{name}': {e}"))?;
    let cap = (*budget).min(MAX_ARCHIVE_ENTRY_BYTES);
    let mut buf = Vec::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed decompressing ZIP entry '{name}': {e}"))?;
    if buf.len() as u64 > cap {
        return Err(format!("ZIP entry '{name}' exceeds size safety limit"));
    }
    *budget = budget.saturating_sub(buf.len() as u64);
    Ok(buf)
}

fn parse_shared_strings(xml_bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut rdr = XmlReader::from_reader(xml_bytes);
    rdr.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut shared = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut cur = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name_bytes(e.name().as_ref()) {
                b"si" => {
                    in_si = true;
                    cur.clear();
                }
                b"t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match local_name_bytes(e.name().as_ref()) {
                b"t" => in_t = false,
                b"si" => {
                    in_si = false;
                    shared.push(std::mem::take(&mut cur));
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_t => {
                let s = t.unescape().map_err(|e| format!("Invalid sharedStrings XML: {e}"))?;
                cur.push_str(&s);
            }
            Ok(Event::CData(c)) if in_t => {
                cur.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Invalid sharedStrings XML: {e}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(shared)
}

fn parse_xlsx_cell_value(cell_type: &str, raw: String, shared: &[String]) -> Value {
    match cell_type {
        "s" => {
            let idx = raw.trim().parse::<usize>().ok();
            let text = idx.and_then(|i| shared.get(i)).cloned().unwrap_or(raw);
            Value::String(text)
        }
        "b" => Value::Bool(raw.trim() == "1" || raw.trim().eq_ignore_ascii_case("true")),
        "inlineStr" | "str" | "e" => Value::String(raw),
        _ => {
            let trimmed = raw.trim();
            if let Ok(i) = trimmed.parse::<i64>() {
                Value::Number(Number::from(i))
            } else if let Ok(f) = trimmed.parse::<f64>() {
                Number::from_f64(f)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(raw))
            } else {
                Value::String(raw)
            }
        }
    }
}

fn read_xlsx_rows(content: &[u8]) -> Result<Value, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(content)).map_err(|e| format!("Invalid XLSX archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("XLSX archive exceeds entry count limit".to_string());
    }

    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let mut has_shared = false;
    let mut sheet_names = Vec::new();
    for i in 0..archive.len() {
        let name = archive
            .by_index(i)
            .map_err(|e| format!("Invalid XLSX entry: {e}"))?
            .name()
            .to_string();
        if name == "xl/sharedStrings.xml" {
            has_shared = true;
        } else if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
            sheet_names.push(name);
        }
    }
    sheet_names.sort();
    let Some(first_sheet) = sheet_names.first() else {
        return Ok(Value::Array(Vec::new()));
    };

    let shared = if has_shared {
        let ss_bytes = read_zip_entry_bounded(&mut archive, "xl/sharedStrings.xml", &mut budget)?;
        parse_shared_strings(&ss_bytes)?
    } else {
        Vec::new()
    };

    let sheet_bytes = read_zip_entry_bounded(&mut archive, first_sheet, &mut budget)?;
    let mut rdr = XmlReader::from_reader(sheet_bytes.as_slice());
    rdr.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut cur_row: Vec<Value> = Vec::new();
    let mut in_row = false;
    let mut in_cell = false;
    let mut in_val = false;
    let mut in_inline_t = false;
    let mut cell_type = String::new();
    let mut cell_col: Option<usize> = None;
    let mut cell_buf = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name_bytes(e.name().as_ref()) {
                b"row" => {
                    in_row = true;
                    cur_row.clear();
                }
                b"c" if in_row => {
                    in_cell = true;
                    cell_type.clear();
                    cell_col = None;
                    cell_buf.clear();
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"t" => {
                                cell_type = String::from_utf8_lossy(&attr.value).into_owned();
                            }
                            b"r" => {
                                let r_str = String::from_utf8_lossy(&attr.value);
                                cell_col = parse_cell_ref_col(&r_str)?;
                            }
                            _ => {}
                        }
                    }
                }
                b"v" if in_cell => in_val = true,
                b"t" if in_cell => in_inline_t = true,
                _ => {}
            },
            Ok(Event::End(e)) => match local_name_bytes(e.name().as_ref()) {
                b"v" => in_val = false,
                b"t" => in_inline_t = false,
                b"c" if in_cell => {
                    in_cell = false;
                    let val = parse_xlsx_cell_value(&cell_type, std::mem::take(&mut cell_buf), &shared);
                    let target_col = cell_col.unwrap_or(cur_row.len());
                    if target_col >= MAX_XLSX_COLS {
                        return Err(format!(
                            "XLSX cell column index exceeds limit ({MAX_XLSX_COLS})"
                        ));
                    }
                    if target_col > cur_row.len() {
                        cur_row.resize(target_col, Value::String(String::new()));
                    }
                    if target_col == cur_row.len() {
                        cur_row.push(val);
                    } else {
                        cur_row[target_col] = val;
                    }
                }
                b"row" if in_row => {
                    in_row = false;
                    let has_data = cur_row.iter().any(|v| match v {
                        Value::String(s) => !s.is_empty(),
                        Value::Null => false,
                        _ => true,
                    });
                    if has_data {
                        rows.push(std::mem::take(&mut cur_row));
                    } else {
                        cur_row.clear();
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_val || in_inline_t => {
                let s = t.unescape().map_err(|e| format!("Invalid XLSX sheet XML: {e}"))?;
                cell_buf.push_str(&s);
            }
            Ok(Event::CData(c)) if in_val || in_inline_t => {
                cell_buf.push_str(&String::from_utf8_lossy(c.as_ref()));
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Invalid XLSX sheet XML: {e}")),
            _ => {}
        }
        buf.clear();
    }

    if rows.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let headers: Vec<String> = rows[0]
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let s = value_to_plain_string(v);
            if s.is_empty() {
                format!("col_{}", i + 1)
            } else {
                s
            }
        })
        .collect();

    let objects: Vec<Value> = rows[1..]
        .iter()
        .map(|row| {
            let mut obj = Map::with_capacity(headers.len());
            for (i, h) in headers.iter().enumerate() {
                let val = row
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                obj.insert(h.clone(), val);
            }
            Value::Object(obj)
        })
        .collect();
    Ok(Value::Array(objects))
}

fn value_to_plain_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn sanitize_toml_value(val: &Value) -> toml::Value {
    match val {
        Value::Null => toml::Value::String(String::new()),
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                toml::Value::Integer(i)
            } else {
                toml::Value::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(arr) => {
            toml::Value::Array(arr.iter().map(sanitize_toml_value).collect())
        }
        Value::Object(map) => {
            // Emit scalar keys before table/array-of-table keys for valid TOML serialization.
            let mut scalars = toml::map::Map::new();
            let mut tables = toml::map::Map::new();
            for (k, v) in map {
                let is_table_like = matches!(v, Value::Object(_))
                    || matches!(v, Value::Array(a) if a.iter().any(|x| x.is_object()));
                let tv = sanitize_toml_value(v);
                if is_table_like {
                    tables.insert(k.clone(), tv);
                } else {
                    scalars.insert(k.clone(), tv);
                }
            }
            scalars.extend(tables);
            toml::Value::Table(scalars)
        }
    }
}

fn dump_toml(data: &Value) -> Result<String, String> {
    let wrapped = match data {
        Value::Object(_) => sanitize_toml_value(data),
        Value::Array(_) => {
            let mut map = toml::map::Map::new();
            map.insert("items".to_string(), sanitize_toml_value(data));
            toml::Value::Table(map)
        }
        other => {
            let mut map = toml::map::Map::new();
            map.insert(
                "items".to_string(),
                toml::Value::Array(vec![sanitize_toml_value(other)]),
            );
            toml::Value::Table(map)
        }
    };
    toml::to_string_pretty(&wrapped).map_err(|e| format!("Failed serializing TOML: {e}"))
}

fn toml_to_json(val: toml::Value) -> Value {
    match val {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::Number(Number::from(i)),
        toml::Value::Float(f) => Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(arr) => Value::Array(arr.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(tbl) => {
            let mut map = Map::new();
            for (k, v) in tbl {
                map.insert(k, toml_to_json(v));
            }
            Value::Object(map)
        }
    }
}

struct XmlNode {
    tag: String,
    attrs: Map<String, Value>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn into_json(self) -> Value {
        if self.children.is_empty() {
            let trimmed = self.text.trim();
            if self.attrs.is_empty() {
                return Value::String(trimmed.to_string());
            }
            let mut out = self.attrs;
            if !trimmed.is_empty() {
                out.insert("_text".to_string(), Value::String(trimmed.to_string()));
            }
            return Value::Object(out);
        }

        let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for ch in self.children {
            grouped.entry(ch.tag.clone()).or_default().push(ch.into_json());
        }
        let mut res = self.attrs;
        for (tag, mut vals) in grouped {
            if vals.len() == 1 {
                res.insert(tag, vals.pop().unwrap());
            } else {
                res.insert(tag, Value::Array(vals));
            }
        }
        Value::Object(res)
    }
}

fn parse_xml_to_json(xml_text: &str) -> Result<Value, String> {
    let mut rdr = XmlReader::from_str(xml_text);
    rdr.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;

    loop {
        match rdr.read_event() {
            Ok(Event::Start(e)) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err("XML nesting depth limit exceeded".to_string());
                }
                let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let mut attrs = Map::new();
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let v = attr
                        .unescape_value()
                        .map_err(|err| format!("Invalid XML attribute: {err}"))?
                        .into_owned();
                    attrs.insert(k, Value::String(v));
                }
                stack.push(XmlNode {
                    tag,
                    attrs,
                    text: String::new(),
                    children: Vec::new(),
                });
            }
            Ok(Event::Empty(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let mut attrs = Map::new();
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let v = attr
                        .unescape_value()
                        .map_err(|err| format!("Invalid XML attribute: {err}"))?
                        .into_owned();
                    attrs.insert(k, Value::String(v));
                }
                let node = XmlNode {
                    tag,
                    attrs,
                    text: String::new(),
                    children: Vec::new(),
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
            }
            Ok(Event::Text(t)) => {
                if let Some(top) = stack.last_mut() {
                    let s = t.unescape().map_err(|e| format!("Invalid XML text: {e}"))?;
                    top.text.push_str(&s);
                }
            }
            Ok(Event::CData(c)) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&String::from_utf8_lossy(c.as_ref()));
                }
            }
            Ok(Event::End(_)) => {
                let Some(node) = stack.pop() else {
                    return Err("Malformed XML closing tag".to_string());
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Invalid XML payload: {e}")),
            _ => {}
        }
    }

    if !stack.is_empty() {
        return Err("Unclosed XML tag".to_string());
    }
    let Some(root_node) = root else {
        return Err("XML document has no root element".to_string());
    };
    let obj = root_node.into_json();
    if let Value::Object(ref map) = obj {
        if map.len() == 1 {
            if let Some(Value::Array(arr)) = map.values().next() {
                return Ok(Value::Array(arr.clone()));
            }
        }
    }
    Ok(obj)
}

fn sanitize_xml_tag(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        return "item".to_string();
    }
    if s.as_bytes()[0].is_ascii_digit() {
        s.insert_str(0, "item_");
    }
    s
}

fn write_xml_value(
    writer: &mut quick_xml::Writer<Vec<u8>>,
    tag: &str,
    val: &Value,
) -> Result<(), String> {
    let safe_tag = sanitize_xml_tag(tag);
    match val {
        Value::Object(map) => {
            writer
                .write_event(Event::Start(BytesStart::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
            for (k, v) in map {
                if let Value::Array(arr) = v {
                    for item in arr {
                        write_xml_value(writer, k, item)?;
                    }
                } else {
                    write_xml_value(writer, k, v)?;
                }
            }
            writer
                .write_event(Event::End(BytesEnd::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
        }
        Value::Array(arr) => {
            writer
                .write_event(Event::Start(BytesStart::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
            for item in arr {
                write_xml_value(writer, "item", item)?;
            }
            writer
                .write_event(Event::End(BytesEnd::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
        }
        Value::Null => {
            writer
                .write_event(Event::Empty(BytesStart::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
        }
        other => {
            let text = value_to_plain_string(other);
            writer
                .write_event(Event::Start(BytesStart::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
            writer
                .write_event(Event::Text(BytesText::new(&text)))
                .map_err(|e| format!("XML write error: {e}"))?;
            writer
                .write_event(Event::End(BytesEnd::new(&safe_tag)))
                .map_err(|e| format!("XML write error: {e}"))?;
        }
    }
    Ok(())
}

fn dump_xml(data: &Value) -> Result<String, String> {
    let mut writer = quick_xml::Writer::new_with_indent(Vec::new(), b' ', 2);
    write_xml_value(&mut writer, "root", data)?;
    let body = String::from_utf8(writer.into_inner())
        .map_err(|e| format!("XML encoding error: {e}"))?;
    Ok(format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{body}"))
}

fn load_structured_data(content: &[u8], src_ext: &str) -> Result<Value, String> {
    if src_ext == "xlsx" {
        return read_xlsx_rows(content);
    }
    let lossy = String::from_utf8_lossy(content);
    let text = strip_bom(&lossy);
    match src_ext {
        "csv" => {
            let mut rdr = csv::ReaderBuilder::new()
                .flexible(true)
                .from_reader(text.as_bytes());
            let headers: Vec<String> = rdr
                .headers()
                .map_err(|e| format!("Invalid CSV header: {e}"))?
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    if h.is_empty() {
                        format!("col_{}", i + 1)
                    } else {
                        h.to_string()
                    }
                })
                .collect();
            let mut rows = Vec::new();
            for rec in rdr.records() {
                let rec = rec.map_err(|e| format!("Invalid CSV row: {e}"))?;
                let mut map = Map::with_capacity(headers.len());
                for (i, h) in headers.iter().enumerate() {
                    let val = rec.get(i).unwrap_or("").to_string();
                    map.insert(h.clone(), Value::String(val));
                }
                rows.push(Value::Object(map));
            }
            Ok(Value::Array(rows))
        }
        "json" => serde_json::from_str(text).map_err(|e| format!("Invalid JSON payload: {e}")),
        "jsonl" | "ndjson" => {
            let mut rows = Vec::new();
            for line in text.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    let v: Value = serde_json::from_str(trimmed)
                        .map_err(|e| format!("Invalid JSONL line: {e}"))?;
                    rows.push(v);
                }
            }
            Ok(Value::Array(rows))
        }
        "yaml" | "yml" => {
            serde_yaml::from_str(text).map_err(|e| format!("Invalid YAML payload: {e}"))
        }
        "toml" => {
            let parsed: toml::Value =
                toml::from_str(text).map_err(|e| format!("Invalid TOML payload: {e}"))?;
            let json_val = toml_to_json(parsed);
            if let Value::Object(ref map) = json_val {
                if map.len() == 1 {
                    if let Some(Value::Array(arr)) = map.get("items") {
                        return Ok(Value::Array(arr.clone()));
                    }
                }
            }
            Ok(json_val)
        }
        "xml" => parse_xml_to_json(text),
        _ => Err(format!("Unsupported structured data input: .{src_ext}")),
    }
}

fn to_rows(data: &Value) -> (Vec<String>, Vec<Vec<Value>>) {
    let effective = match data {
        Value::Object(map) if map.len() == 1 => match map.values().next() {
            Some(Value::Array(arr)) => Value::Array(arr.clone()),
            _ => data.clone(),
        },
        _ => data.clone(),
    };

    match effective {
        Value::Array(arr) if !arr.is_empty() && arr.iter().all(Value::is_object) => {
            let mut keys: Vec<String> = Vec::new();
            for row in &arr {
                if let Value::Object(map) = row {
                    for k in map.keys() {
                        if !keys.contains(k) {
                            keys.push(k.clone());
                        }
                    }
                }
            }
            let rows = arr
                .into_iter()
                .map(|row| {
                    let map = row.as_object();
                    keys.iter()
                        .map(|k| {
                            map.and_then(|m| m.get(k))
                                .cloned()
                                .unwrap_or_else(|| Value::String(String::new()))
                        })
                        .collect()
                })
                .collect();
            (keys, rows)
        }
        Value::Object(map) => {
            let rows = map
                .into_iter()
                .map(|(k, v)| vec![Value::String(k), v])
                .collect();
            (vec!["Key".to_string(), "Value".to_string()], rows)
        }
        Value::Array(arr) => {
            let rows = arr.into_iter().map(|v| vec![v]).collect();
            (vec!["Value".to_string()], rows)
        }
        other => (vec!["Value".to_string()], vec![vec![other]]),
    }
}

fn render_html_table(headers: &[String], rows: &[Vec<Value>]) -> String {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset='utf-8'><style>\
         table { border-collapse: collapse; width: 100%; font-family: sans-serif; }\
         th, td { border: 1px solid #ddd; padding: 8px; text-align: left; }\
         th { background-color: #f2f2f2; } tr:nth-child(even){ background-color: #f9f9f9; }\
         </style></head><body><table>\n<tr>",
    );
    for h in headers {
        out.push_str("<th>");
        out.push_str(&escape_html(h));
        out.push_str("</th>");
    }
    out.push_str("</tr>\n");
    for row in rows {
        out.push_str("<tr>");
        for val in row {
            out.push_str("<td>");
            out.push_str(&escape_html(&value_to_plain_string(val)));
            out.push_str("</td>");
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table></body></html>");
    out
}

fn convert_csv_to_html(content: &[u8], out_path: &Path) -> Result<(), String> {
    let text = String::from_utf8_lossy(content);
    let trimmed = strip_bom(&text);
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(trimmed.as_bytes());
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset='utf-8'><style>\
         table { border-collapse: collapse; width: 100%; font-family: sans-serif; }\
         th, td { border: 1px solid #ddd; padding: 8px; text-align: left; }\
         th { background-color: #f2f2f2; } tr:nth-child(even){ background-color: #f9f9f9; }\
         </style></head><body><table>\n",
    );
    for (idx, rec) in rdr.records().enumerate() {
        let rec = rec.map_err(|e| format!("Invalid CSV row: {e}"))?;
        let tag = if idx == 0 { "th" } else { "td" };
        out.push_str("<tr>");
        for c in rec.iter() {
            out.push('<');
            out.push_str(tag);
            out.push('>');
            out.push_str(&escape_html(c));
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</table></body></html>");
    fs::write(out_path, out).map_err(|e| format!("Failed writing HTML output: {e}"))
}

/// Cross-converts between JSON, JSONL, YAML, TOML, XML, CSV, XLSX, HTML, and TXT.
pub fn convert_structured_data(
    content: &[u8],
    src_ext: &str,
    target: &str,
    out_path: &Path,
) -> Result<(), String> {
    if src_ext == "csv" && target == "xlsx" {
        return convert_csv_to_xlsx(content, out_path);
    }
    if src_ext == "csv" && target == "html" {
        return convert_csv_to_html(content, out_path);
    }

    let data = load_structured_data(content, src_ext)?;
    match target {
        "json" | "txt" => {
            let pretty = serde_json::to_string_pretty(&data)
                .map_err(|e| format!("JSON serialize error: {e}"))?;
            fs::write(out_path, pretty).map_err(|e| format!("Write error: {e}"))
        }
        "jsonl" | "ndjson" => {
            let items: Vec<&Value> = match &data {
                Value::Array(arr) => arr.iter().collect(),
                single => vec![single],
            };
            let mut out = String::new();
            for item in items {
                let line = serde_json::to_string(item)
                    .map_err(|e| format!("JSONL serialize error: {e}"))?;
                out.push_str(&line);
                out.push('\n');
            }
            fs::write(out_path, out).map_err(|e| format!("Write error: {e}"))
        }
        "yaml" | "yml" => {
            let yml = serde_yaml::to_string(&data)
                .map_err(|e| format!("YAML serialize error: {e}"))?;
            fs::write(out_path, yml).map_err(|e| format!("Write error: {e}"))
        }
        "toml" => {
            let tml = dump_toml(&data)?;
            fs::write(out_path, tml).map_err(|e| format!("Write error: {e}"))
        }
        "xml" => {
            let xml = dump_xml(&data)?;
            fs::write(out_path, xml).map_err(|e| format!("Write error: {e}"))
        }
        "csv" => {
            let (headers, rows) = to_rows(&data);
            let mut buf = Vec::new();
            {
                let mut wtr = csv::Writer::from_writer(&mut buf);
                wtr.write_record(&headers)
                    .map_err(|e| format!("CSV header write error: {e}"))?;
                for row in rows {
                    let cells: Vec<String> = row.iter().map(value_to_plain_string).collect();
                    wtr.write_record(&cells)
                        .map_err(|e| format!("CSV row write error: {e}"))?;
                }
                wtr.flush().map_err(|e| format!("CSV flush error: {e}"))?;
            }
            fs::write(out_path, buf).map_err(|e| format!("Write error: {e}"))
        }
        "xlsx" => {
            let (headers, rows) = to_rows(&data);
            write_xlsx_from_rows(&headers, &rows, out_path)
        }
        "html" => {
            let (headers, rows) = to_rows(&data);
            let html = render_html_table(&headers, &rows);
            fs::write(out_path, html).map_err(|e| format!("Write error: {e}"))
        }
        _ => Err(format!("Unsupported structured data target: .{target}")),
    }
}

// =============================================================================
// Subtitle Conversions (SRT, VTT, ASS, SSA, SMI/SAMI, LRC, TXT)
// =============================================================================

fn fmt_ms(ms: u64, sep: char) -> String {
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1_000;
    let rem = ms % 1_000;
    format!("{h:02}:{m:02}:{s:02}{sep}{rem:03}")
}

fn fmt_ass_ts(ms: u64) -> String {
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1_000;
    let cs = (ms % 1_000) / 10;
    format!("{h}:{m:02}:{s:02}.{cs:02}")
}

fn parse_frac_ms(frac: &str) -> u64 {
    let digits: String = frac.chars().filter(char::is_ascii_digit).take(3).collect();
    if digits.is_empty() {
        return 0;
    }
    match digits.len() {
        1 => digits.parse::<u64>().unwrap_or(0) * 100,
        2 => digits.parse::<u64>().unwrap_or(0) * 10,
        _ => digits.parse::<u64>().unwrap_or(0),
    }
}

fn parse_ts_ms(raw: &str) -> u64 {
    let token = raw.split_whitespace().next().unwrap_or("");
    let (hms_part, frac_part) = match token.rfind(['.', ',']) {
        Some(idx) => (&token[..idx], &token[idx + 1..]),
        None => (token, ""),
    };
    let nums: Vec<u64> = hms_part
        .split(':')
        .filter_map(|p| p.parse::<u64>().ok())
        .collect();
    let (h, m, s) = match nums.as_slice() {
        [hh, mm, ss] => (*hh, *mm, *ss),
        [mm, ss] => (0, *mm, *ss),
        _ => return 0,
    };
    ((h * 60 + m) * 60 + s) * 1_000 + parse_frac_ms(frac_part)
}

fn strip_delimited(input: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    for ch in input.chars() {
        if ch == open {
            depth += 1;
        } else if ch == close && depth > 0 {
            depth -= 1;
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out
}

fn replace_br_ascii_ci(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if lower[i..].starts_with("<br") {
            if let Some(rel_gt) = lower[i..].find('>') {
                let tag = &lower[i..=i + rel_gt];
                if tag == "<br>" || tag == "<br/>" || tag == "<br />" {
                    out.push('\n');
                    i += rel_gt + 1;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_subtitles(content: &[u8], src_ext: &str) -> Vec<(u64, u64, String)> {
    let lossy = String::from_utf8_lossy(content);
    let normalized = strip_bom(&lossy).replace("\r\n", "\n").replace('\r', "\n");
    let mut cues: Vec<(u64, u64, String)> = Vec::new();

    match src_ext {
        "srt" | "vtt" => {
            let body = if normalized
                .get(..6)
                .map(|s| s.eq_ignore_ascii_case("WEBVTT"))
                .unwrap_or(false)
            {
                normalized
                    .split_once("\n\n")
                    .map(|(_, rest)| rest)
                    .unwrap_or("")
            } else {
                normalized.as_str()
            };
            for block in body.trim().split("\n\n") {
                let lines: Vec<&str> = block
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                let Some(ts_idx) = lines.iter().position(|l| l.contains("-->")) else {
                    continue;
                };
                let Some((s_raw, e_raw)) = lines[ts_idx].split_once("-->") else {
                    continue;
                };
                let s_ms = parse_ts_ms(s_raw);
                let e_ms = parse_ts_ms(e_raw);
                let joined = lines[ts_idx + 1..].join("\n");
                let cleaned = strip_delimited(&joined, '<', '>').trim().to_string();
                if !cleaned.is_empty() {
                    cues.push((s_ms, e_ms.max(s_ms + 500), cleaned));
                }
            }
        }
        "ass" | "ssa" => {
            let (mut s_idx, mut e_idx, mut t_idx, mut n_fields) = (1usize, 2usize, 9usize, 10usize);
            for line in normalized.lines() {
                let trimmed = line.trim();
                if let Some((key, rest)) = trimmed.split_once(':') {
                    let key_l = key.trim().to_ascii_lowercase();
                    if key_l == "format" {
                        let cols: Vec<String> = rest
                            .split(',')
                            .map(|c| c.trim().to_ascii_lowercase())
                            .collect();
                        if let (Some(si), Some(ei), Some(ti)) = (
                            cols.iter().position(|c| c == "start"),
                            cols.iter().position(|c| c == "end"),
                            cols.iter().position(|c| c == "text"),
                        ) {
                            s_idx = si;
                            e_idx = ei;
                            t_idx = ti;
                            n_fields = cols.len();
                        }
                    } else if key_l == "dialogue" {
                        let parts: Vec<&str> = rest.splitn(n_fields, ',').collect();
                        if parts.len() > s_idx.max(e_idx).max(t_idx) {
                            let s_ms = parse_ts_ms(parts[s_idx]);
                            let e_ms = parse_ts_ms(parts[e_idx]);
                            let raw_txt = strip_delimited(parts[t_idx], '{', '}');
                            let clean = raw_txt
                                .replace("\\N", "\n")
                                .replace("\\n", "\n")
                                .replace("\\h", " ")
                                .trim()
                                .to_string();
                            if !clean.is_empty() {
                                cues.push((s_ms, e_ms.max(s_ms + 500), clean));
                            }
                        }
                    }
                }
            }
        }
        "smi" | "sami" => {
            let lower = normalized.to_ascii_lowercase();
            let mut syncs: Vec<(u64, String)> = Vec::new();
            let mut cursor = 0usize;
            while let Some(pos) = lower[cursor..].find("<sync") {
                let tag_start = cursor + pos;
                let Some(gt_rel) = lower[tag_start..].find('>') else {
                    break;
                };
                let tag_end = tag_start + gt_rel;
                let tag_l = &lower[tag_start..=tag_end];
                let start_ms = tag_l
                    .find("start")
                    .and_then(|p| tag_l[p + 5..].split_once('='))
                    .map(|(_, rhs)| {
                        let digits: String = rhs
                            .trim_start()
                            .trim_start_matches(['"', '\''])
                            .chars()
                            .take_while(char::is_ascii_digit)
                            .collect();
                        digits.parse::<u64>().unwrap_or(0)
                    })
                    .unwrap_or(0);
                let content_start = tag_end + 1;
                let next_sync = lower[content_start..].find("<sync");
                let end_body = lower[content_start..].find("</body>");
                let seg_end = match (next_sync, end_body) {
                    (Some(a), Some(b)) => content_start + a.min(b),
                    (Some(a), None) => content_start + a,
                    (None, Some(b)) => content_start + b,
                    (None, None) => normalized.len(),
                };
                let seg = &normalized[content_start..seg_end];
                let with_nl = replace_br_ascii_ci(seg);
                let no_tags = strip_delimited(&with_nl, '<', '>');
                let decoded = xml_unescape_text(&no_tags).trim().to_string();
                syncs.push((start_ms, decoded));
                cursor = seg_end;
            }
            for i in 0..syncs.len() {
                if !syncs[i].1.is_empty() {
                    let s_ms = syncs[i].0;
                    let e_ms = syncs
                        .get(i + 1)
                        .map(|n| n.0)
                        .unwrap_or_else(|| s_ms.saturating_add(4_000));
                    cues.push((s_ms, e_ms.max(s_ms + 500), syncs[i].1.clone()));
                }
            }
        }
        "lrc" => {
            let mut items: Vec<(u64, String)> = Vec::new();
            for line in normalized.lines() {
                let mut tags_ms = Vec::new();
                let mut rest = line;
                while let Some(open) = rest.find('[') {
                    let Some(close_rel) = rest[open..].find(']') else {
                        break;
                    };
                    let inner = &rest[open + 1..open + close_rel];
                    if let Some((mm_s, ss_s)) = inner.split_once(':') {
                        if mm_s.chars().all(|c| c.is_ascii_digit()) && !mm_s.is_empty() {
                            let (sec_s, frac_s) = match ss_s.split_once(['.', ':']) {
                                Some((a, b)) => (a, b),
                                None => (ss_s, ""),
                            };
                            if !sec_s.is_empty() && sec_s.chars().all(|c| c.is_ascii_digit()) {
                                let mm = mm_s.parse::<u64>().unwrap_or(0);
                                let ss = sec_s.parse::<u64>().unwrap_or(0);
                                tags_ms.push((mm * 60 + ss) * 1_000 + parse_frac_ms(frac_s));
                            }
                        }
                    }
                    rest = &rest[open + close_rel + 1..];
                }
                if tags_ms.is_empty() {
                    continue;
                }
                let txt = strip_delimited(line, '[', ']').trim().to_string();
                for ms in tags_ms {
                    items.push((ms, txt.clone()));
                }
            }
            items.sort_by_key(|x| x.0);
            for i in 0..items.len() {
                if !items[i].1.is_empty() {
                    let s_ms = items[i].0;
                    let e_ms = items
                        .get(i + 1)
                        .map(|n| n.0)
                        .unwrap_or_else(|| s_ms.saturating_add(4_000));
                    cues.push((s_ms, e_ms.max(s_ms + 500), items[i].1.clone()));
                }
            }
        }
        _ => {}
    }

    cues
}

/// Converts subtitle files between SRT, VTT, ASS, SSA, SMI/SAMI, LRC, and TXT.
pub fn convert_subtitles(
    content: &[u8],
    src_ext: &str,
    target: &str,
    out_path: &Path,
) -> Result<(), String> {
    let cues = parse_subtitles(content, src_ext);
    let out = match target {
        "srt" => cues
            .iter()
            .enumerate()
            .map(|(i, (s, e, t))| {
                format!("{}\n{} --> {}\n{}", i + 1, fmt_ms(*s, ','), fmt_ms(*e, ','), t)
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        "vtt" => {
            let body = cues
                .iter()
                .map(|(s, e, t)| format!("{} --> {}\n{}", fmt_ms(*s, '.'), fmt_ms(*e, '.'), t))
                .collect::<Vec<_>>()
                .join("\n\n");
            format!("WEBVTT\n\n{body}")
        }
        "ass" | "ssa" => {
            let mut s = String::from(
                "[Script Info]\nScriptType: v4.00+\n\n\
                 [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                 Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,1,2,10,10,10,1\n\n\
                 [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
            );
            for (start, end, text) in &cues {
                let escaped = text.replace('\n', "\\N");
                s.push_str(&format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
                    fmt_ass_ts(*start),
                    fmt_ass_ts(*end),
                    escaped
                ));
            }
            s
        }
        "smi" | "sami" => {
            let mut body = String::new();
            for (start, end, text) in &cues {
                let html_txt = escape_html(text).replace('\n', "<br>");
                body.push_str(&format!(
                    "<SYNC Start={start}><P Class=ENCC>{html_txt}</P>\n<SYNC Start={end}><P Class=ENCC>&nbsp;</P>\n"
                ));
            }
            format!("<SAMI>\n<BODY>\n{body}</BODY>\n</SAMI>\n")
        }
        "lrc" => {
            let mut lines = Vec::with_capacity(cues.len());
            for (start, _, text) in &cues {
                let m = start / 60_000;
                let sec = (start % 60_000) / 1_000;
                let cs = (start % 1_000) / 10;
                lines.push(format!("[{m:02}:{sec:02}.{cs:02}] {}", text.replace('\n', " ")));
            }
            format!("{}\n", lines.join("\n"))
        }
        _ => {
            let lines: Vec<&str> = cues.iter().map(|(_, _, t)| t.as_str()).collect();
            format!("{}\n", lines.join("\n"))
        }
    };
    fs::write(out_path, out).map_err(|e| format!("Failed writing subtitle output: {e}"))
}

// =============================================================================
// Archive Conversions (ZIP, TAR, TAR.GZ, TAR.BZ2, TAR.XZ, 7Z/RAR fallback)
// =============================================================================

fn safe_extract_zip(content: &[u8], dest_dir: &Path) -> Result<(), String> {
    let mut archive =
        ZipArchive::new(Cursor::new(content)).map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(format!(
            "Archive exceeds maximum entry limit ({MAX_ARCHIVE_ENTRIES})"
        ));
    }
    let mut total_bytes = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Failed reading ZIP member: {e}"))?;
        if let Some(mode) = entry.unix_mode() {
            if (mode >> 12) == 0o12 {
                return Err(format!(
                    "Unsafe symlink entry rejected: {}",
                    entry.name()
                ));
            }
        }
        let rel = validate_archive_entry_path(entry.name())?;
        let target = dest_dir.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("Failed creating archive subdir: {e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating archive parent dir: {e}"))?;
        }
        let remaining = MAX_ARCHIVE_TOTAL_BYTES.saturating_sub(total_bytes);
        let entry_cap = remaining.min(MAX_ARCHIVE_ENTRY_BYTES);
        let mut out = File::create(&target)
            .map_err(|e| format!("Failed creating extracted file: {e}"))?;
        let copied = io::copy(&mut entry.by_ref().take(entry_cap.saturating_add(1)), &mut out)
            .map_err(|e| format!("Failed extracting ZIP entry: {e}"))?;
        if copied > entry_cap {
            return Err("Archive exceeds maximum decompressed size safety limit (100 MiB)".to_string());
        }
        total_bytes = total_bytes.saturating_add(copied);
    }
    Ok(())
}

fn safe_extract_tar<R: Read>(reader: R, dest_dir: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|e| format!("Invalid TAR archive: {e}"))?;
    let mut count = 0usize;
    let mut total_bytes = 0u64;

    for entry_res in entries {
        count += 1;
        if count > MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "Archive exceeds maximum entry limit ({MAX_ARCHIVE_ENTRIES})"
            ));
        }
        let mut entry = entry_res.map_err(|e| format!("Invalid TAR entry: {e}"))?;
        let etype = entry.header().entry_type();
        if etype.is_symlink() || etype.is_hard_link() {
            return Err("Unsafe symlink or hardlink entry rejected".to_string());
        }
        let raw_path = entry
            .path()
            .map_err(|e| format!("Invalid TAR entry path: {e}"))?
            .to_string_lossy()
            .into_owned();
        let rel = validate_archive_entry_path(&raw_path)?;
        let target = dest_dir.join(&rel);

        if etype.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("Failed creating TAR subdir: {e}"))?;
            continue;
        }
        if !etype.is_file() {
            return Err(format!("Unsupported special TAR entry rejected: {raw_path}"));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating TAR parent dir: {e}"))?;
        }
        let remaining = MAX_ARCHIVE_TOTAL_BYTES.saturating_sub(total_bytes);
        let entry_cap = remaining.min(MAX_ARCHIVE_ENTRY_BYTES);
        let mut out = File::create(&target)
            .map_err(|e| format!("Failed creating extracted TAR file: {e}"))?;
        let copied = io::copy(&mut entry.by_ref().take(entry_cap.saturating_add(1)), &mut out)
            .map_err(|e| format!("Failed extracting TAR entry: {e}"))?;
        if copied > entry_cap {
            return Err("Archive exceeds maximum decompressed size safety limit (100 MiB)".to_string());
        }
        total_bytes = total_bytes.saturating_add(copied);
    }
    Ok(())
}

fn collect_stage_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let Ok(ft) = item.file_type() else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if ft.is_dir() {
                stack.push((item.path(), rel));
            } else if ft.is_file() {
                out.push((rel, item.path()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn clear_dir_contents(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

fn verify_extracted_tree(root: &Path) -> Result<usize, String> {
    let mut stack = vec![(root.to_path_buf(), String::new())];
    let mut count = 0usize;
    let mut total_bytes = 0u64;
    while let Some((dir, prefix)) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|e| format!("Failed inspecting extracted archive dir: {e}"))?;
        for item in entries {
            let entry = item.map_err(|e| format!("Failed reading extracted entry: {e}"))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("Failed stating extracted entry: {e}"))?;
            let ft = meta.file_type();
            if ft.is_symlink() {
                return Err("Unsafe symlink entry rejected from archive".to_string());
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            validate_archive_entry_path(&rel)?;
            count += 1;
            if count > MAX_ARCHIVE_ENTRIES {
                return Err(format!(
                    "Archive exceeds maximum entry limit ({MAX_ARCHIVE_ENTRIES})"
                ));
            }
            if ft.is_dir() {
                stack.push((path, rel));
            } else if ft.is_file() {
                if meta.len() > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err("Archive entry exceeds size safety limit".to_string());
                }
                total_bytes = total_bytes.saturating_add(meta.len());
                if total_bytes > MAX_ARCHIVE_TOTAL_BYTES {
                    return Err(
                        "Archive exceeds maximum decompressed size safety limit (100 MiB)"
                            .to_string(),
                    );
                }
            } else {
                return Err(format!("Unsupported special archive entry rejected: {rel}"));
            }
        }
    }
    Ok(count)
}

fn run_cli_with_timeout(bin: &str, args: &[String], timeout: Duration) -> Result<bool, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Unavailable CLI '{bin}': {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Archive extraction via '{bin}' timed out."));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("Failed monitoring '{bin}': {e}")),
        }
    }
}

fn try_extract_cli_archive(in_file: &Path, stage_dir: &Path, src_ext: &str) -> Result<(), String> {
    let commands: Vec<(&str, Vec<String>)> = vec![
        (
            "7z",
            vec![
                "x".to_string(),
                "-y".to_string(),
                "-bd".to_string(),
                "-p".to_string(),
                format!("-o{}", stage_dir.display()),
                in_file.to_string_lossy().into_owned(),
            ],
        ),
        (
            "tar",
            vec![
                "-xf".to_string(),
                in_file.to_string_lossy().into_owned(),
                "-C".to_string(),
                stage_dir.to_string_lossy().into_owned(),
            ],
        ),
    ];
    for (bin, args) in commands {
        clear_dir_contents(stage_dir);
        match run_cli_with_timeout(bin, &args, CLI_ARCHIVE_TIMEOUT) {
            Ok(true) => match verify_extracted_tree(stage_dir) {
                Ok(n) if n > 0 => return Ok(()),
                Ok(_) => {}
                Err(err) => {
                    clear_dir_contents(stage_dir);
                    return Err(err);
                }
            },
            Ok(false) | Err(_) => {
                clear_dir_contents(stage_dir);
            }
        }
    }
    Err(format!(
        "Could not extract '.{src_ext}' archive in this offline environment."
    ))
}

fn write_tar_entries<W: Write>(writer: W, files: &[(String, PathBuf)]) -> Result<W, String> {
    let mut builder = tar::Builder::new(writer);
    for (rel, path) in files {
        builder
            .append_path_with_name(path, rel)
            .map_err(|e| format!("Failed writing TAR entry '{rel}': {e}"))?;
    }
    builder
        .into_inner()
        .map_err(|e| format!("Failed finalizing TAR stream: {e}"))
}

/// Converts between ZIP, TAR, TAR.GZ, TAR.BZ2, TAR.XZ (plus optional 7z/RAR host CLI),
/// or packs any non-archive file into a target archive format.
pub fn convert_archive(
    content: &[u8],
    src_ext: &str,
    target_ext: &str,
    out_path: &Path,
    original_filename: &str,
    config_home: &Path,
) -> Result<(), String> {
    let stage = TempDirGuard::create_in(config_home, "fastmojo_arch")?;
    let extract_dir = stage.path.join("extracted");
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Failed creating extract directory: {e}"))?;

    if ARCHIVE_EXTENSIONS.contains(&src_ext) {
        match src_ext {
            "zip" => safe_extract_zip(content, &extract_dir)?,
            "tar" => safe_extract_tar(Cursor::new(content), &extract_dir)?,
            "tar.gz" | "tgz" => {
                let gz = GzDecoder::new(Cursor::new(content))
                    .take(MAX_ARCHIVE_TOTAL_BYTES.saturating_add(1));
                safe_extract_tar(gz, &extract_dir)?;
            }
            "tar.bz2" | "tbz2" => {
                let bz = BzDecoder::new(Cursor::new(content))
                    .take(MAX_ARCHIVE_TOTAL_BYTES.saturating_add(1));
                safe_extract_tar(bz, &extract_dir)?;
            }
            "tar.xz" | "txz" => {
                let tmp_tar = stage.path.join("decoded.tar");
                {
                    let tar_file = File::create(&tmp_tar)
                        .map_err(|e| format!("Failed creating XZ staging file: {e}"))?;
                    let mut bounded = BoundedWriter {
                        inner: BufWriter::with_capacity(65_536, tar_file),
                        written: 0,
                        limit: MAX_ARCHIVE_TOTAL_BYTES,
                    };
                    lzma_rs::xz_decompress(&mut BufReader::new(Cursor::new(content)), &mut bounded)
                        .map_err(|e| format!("Invalid XZ archive: {e}"))?;
                    bounded
                        .flush()
                        .map_err(|e| format!("Failed flushing XZ staging file: {e}"))?;
                }
                let tar_reader = File::open(&tmp_tar)
                    .map_err(|e| format!("Failed opening XZ staging file: {e}"))?;
                safe_extract_tar(BufReader::with_capacity(65_536, tar_reader), &extract_dir)?;
            }
            _ => {
                let in_file = stage.path.join(format!("input.{src_ext}"));
                fs::write(&in_file, content)
                    .map_err(|e| format!("Failed staging archive input: {e}"))?;
                try_extract_cli_archive(&in_file, &extract_dir, src_ext)?;
            }
        }
    } else {
        let rel = validate_archive_entry_path(original_filename)?;
        let fname = rel
            .file_name()
            .ok_or_else(|| "Invalid filename to pack".to_string())?;
        fs::write(extract_dir.join(fname), content)
            .map_err(|e| format!("Failed staging file for archive: {e}"))?;
    }

    let files = collect_stage_files(&extract_dir);
    match target_ext {
        "zip" => {
            let file =
                File::create(out_path).map_err(|e| format!("Failed creating output ZIP: {e}"))?;
            let mut zw = ZipWriter::new(BufWriter::with_capacity(65_536, file));
            let opts = fast_deflate_opts();
            for (rel, path) in &files {
                let mut src = File::open(path)
                    .map_err(|e| format!("Failed reading staged file '{rel}': {e}"))?;
                zw.start_file(rel, opts)
                    .map_err(|e| format!("Failed starting ZIP entry '{rel}': {e}"))?;
                io::copy(&mut src, &mut zw)
                    .map_err(|e| format!("Failed copying ZIP entry '{rel}': {e}"))?;
            }
            zw.finish()
                .map_err(|e| format!("Failed finalizing output ZIP: {e}"))?;
        }
        "tar" => {
            let file =
                File::create(out_path).map_err(|e| format!("Failed creating output TAR: {e}"))?;
            let mut writer = write_tar_entries(BufWriter::with_capacity(65_536, file), &files)?;
            writer
                .flush()
                .map_err(|e| format!("Failed flushing output TAR: {e}"))?;
        }
        "tar.gz" => {
            let file =
                File::create(out_path).map_err(|e| format!("Failed creating output TAR.GZ: {e}"))?;
            let enc = GzEncoder::new(BufWriter::with_capacity(65_536, file), GzCompression::fast());
            let mut finished = write_tar_entries(enc, &files)?
                .finish()
                .map_err(|e| format!("Failed finalizing GZ stream: {e}"))?;
            finished
                .flush()
                .map_err(|e| format!("Failed flushing output TAR.GZ: {e}"))?;
        }
        "tar.bz2" => {
            let file = File::create(out_path)
                .map_err(|e| format!("Failed creating output TAR.BZ2: {e}"))?;
            let enc = BzEncoder::new(
                BufWriter::with_capacity(65_536, file),
                BzCompression::fast(),
            );
            let mut finished = write_tar_entries(enc, &files)?
                .finish()
                .map_err(|e| format!("Failed finalizing BZ2 stream: {e}"))?;
            finished
                .flush()
                .map_err(|e| format!("Failed flushing output TAR.BZ2: {e}"))?;
        }
        "tar.xz" => {
            let tmp_tar = stage.path.join("packed.tar");
            {
                let tar_file = File::create(&tmp_tar)
                    .map_err(|e| format!("Failed creating TAR staging file: {e}"))?;
                let mut writer =
                    write_tar_entries(BufWriter::with_capacity(65_536, tar_file), &files)?;
                writer
                    .flush()
                    .map_err(|e| format!("Failed flushing TAR staging file: {e}"))?;
            }
            let tar_reader = File::open(&tmp_tar)
                .map_err(|e| format!("Failed opening TAR staging file: {e}"))?;
            let file = File::create(out_path)
                .map_err(|e| format!("Failed creating output TAR.XZ: {e}"))?;
            let mut out = BufWriter::with_capacity(65_536, file);
            lzma_rs::xz_compress(&mut BufReader::with_capacity(65_536, tar_reader), &mut out)
                .map_err(|e| format!("Failed compressing XZ stream: {e}"))?;
            out.flush()
                .map_err(|e| format!("Failed flushing output TAR.XZ: {e}"))?;
        }
        _ => return Err(format!("Unsupported archive target format: .{target_ext}")),
    }
    Ok(())
}

// =============================================================================
// Batch ZIP (stored temporarily inside config_home, never std::env::temp_dir())
// =============================================================================

/// Builds a batch ZIP archive of all non-hidden, non-ZIP, non-`.tmp` files in `converted_dir`.
/// Returns `(temp_zip_path, file_size)`. Callers stream it via `TempCleanupStream`.
pub fn create_batch_zip(converted_dir: &Path, config_home: &Path) -> io::Result<(PathBuf, u64)> {
    fs::create_dir_all(config_home)?;
    let seq = BATCH_ZIP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_zip = config_temp_path(config_home, "fastmojo_batch", seq, "zip.tmp");

    let build_res = (|| -> io::Result<u64> {
        let out_file = File::create(&tmp_zip)?;
        let mut zw = ZipWriter::new(BufWriter::with_capacity(65_536, out_file));
        let opts = fast_deflate_opts();

        if let Ok(entries) = fs::read_dir(converted_dir) {
            let mut files: Vec<(String, PathBuf)> = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || name.ends_with(".zip") || name.ends_with(".tmp") {
                    continue;
                }
                if entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    files.push((name, entry.path()));
                }
            }
            files.sort_by(|a, b| a.0.cmp(&b.0));

            for (name, path) in files {
                if let Ok(mut src) = File::open(&path) {
                    if zw.start_file(&name, opts).is_ok() {
                        let _ = io::copy(&mut src, &mut zw);
                    }
                }
            }
        }

        let mut finished = zw.finish()?;
        finished.flush()?;
        Ok(finished.into_inner().map_err(io::Error::other)?.metadata()?.len())
    })();

    match build_res {
        Ok(size) => Ok((tmp_zip, size)),
        Err(err) => {
            let _ = fs::remove_file(&tmp_zip);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_path_validator_blocks_traversal_abs_null_and_drives() {
        assert!(validate_archive_entry_path("../evil.txt").is_err());
        assert!(validate_archive_entry_path("sub/../../evil.txt").is_err());
        assert!(validate_archive_entry_path("/etc/passwd").is_err());
        assert!(validate_archive_entry_path("\\windows\\system32").is_err());
        assert!(validate_archive_entry_path("a\0b.txt").is_err());
        assert!(validate_archive_entry_path("C:/evil.txt").is_err());
        assert!(validate_archive_entry_path("").is_err());
        assert_eq!(
            validate_archive_entry_path("folder/hello.txt").unwrap(),
            PathBuf::from("folder/hello.txt")
        );
    }

    #[test]
    fn zip_extraction_rejects_traversal_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            zw.start_file("../evil.txt", fast_deflate_opts()).unwrap();
            zw.write_all(b"pwned").unwrap();
            zw.finish().unwrap();
        }
        let err = safe_extract_zip(&buf.into_inner(), dir.path()).unwrap_err();
        assert!(err.contains("Unsafe"), "unexpected error: {err}");
    }

    #[test]
    fn xlsx_roundtrip_preserves_cell_values_and_types() {
        let dir = tempfile::tempdir().unwrap();
        let xlsx_path = dir.path().join("data.xlsx");
        let input = br#"[{"name":"FastMojo","version":3},{"name":"Vault","version":2}]"#;
        convert_structured_data(input, "json", "xlsx", &xlsx_path).unwrap();
        let xlsx_bytes = fs::read(&xlsx_path).unwrap();
        let out_json_path = dir.path().join("out.json");
        convert_structured_data(&xlsx_bytes, "xlsx", "json", &out_json_path).unwrap();
        let parsed: Value =
            serde_json::from_slice(&fs::read(&out_json_path).unwrap()).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "FastMojo");
        assert_eq!(arr[0]["version"], 3);
        assert_eq!(arr[1]["name"], "Vault");
        assert_eq!(arr[1]["version"], 2);
    }

    #[test]
    fn xlsx_rejects_crafted_huge_column_ref_without_oom() {
        assert!(parse_cell_ref_col("ZZZZZZ1").is_err());
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            zw.start_file("xl/worksheets/sheet1.xml", fast_deflate_opts())
                .unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="ZZZZZZ1" t="inlineStr"><is><t>boom</t></is></c></row></sheetData>
</worksheet>"#,
            )
            .unwrap();
            zw.finish().unwrap();
        }
        let err = read_xlsx_rows(&buf.into_inner()).unwrap_err();
        assert!(err.contains("column limit"), "unexpected error: {err}");
    }

    #[test]
    fn parse_frac_ms_handles_multibyte_utf8_without_panic() {
        assert_eq!(parse_frac_ms("éé"), 0);
        assert_eq!(parse_frac_ms("5"), 500);
        assert_eq!(parse_frac_ms("25"), 250);
        assert_eq!(parse_frac_ms("123"), 123);
    }
}
