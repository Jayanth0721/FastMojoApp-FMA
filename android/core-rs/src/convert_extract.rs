//! Pure-Rust document text extractors (PDF, DOCX, PPTX, HTML, EPUB, RTF) and XML/ZIP helpers
//! shared by convert_docs_media.

use std::io::{self, Cursor, Read};

use flate2::read::ZlibDecoder;
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use zip::ZipArchive;

use crate::convert_data::{
    MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_ENTRY_BYTES, MAX_ARCHIVE_TOTAL_BYTES,
};

pub(crate) fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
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
    out
}

pub(crate) fn read_zip_entry_capped<R: Read + io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    budget: &mut u64,
) -> Result<Vec<u8>, String> {
    let entry = archive
        .by_name(name)
        .map_err(|e| format!("Missing archive entry '{name}': {e}"))?;
    let cap = (*budget).min(MAX_ARCHIVE_ENTRY_BYTES);
    let mut out = Vec::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| format!("Failed reading archive entry '{name}': {e}"))?;
    if out.len() as u64 > cap {
        return Err(format!("Document entry '{name}' exceeds size safety cap"));
    }
    *budget = budget.saturating_sub(out.len() as u64);
    Ok(out)
}

pub(crate) fn local_name(name: &[u8]) -> &[u8] {
    name.rsplit(|&b| b == b':').next().unwrap_or(name)
}

pub(crate) fn parse_pdf_literal_string(bytes: &[u8], start: usize) -> (String, usize) {
    let mut out = Vec::new();
    let mut i = start;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                i += 1;
                match bytes[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'(' => out.push(b'('),
                    b')' => out.push(b')'),
                    b'\\' => out.push(b'\\'),
                    b'0'..=b'7' => {
                        let mut val = bytes[i] - b'0';
                        for _ in 0..2 {
                            if i + 1 < bytes.len() && (b'0'..=b'7').contains(&bytes[i + 1]) {
                                i += 1;
                                val = val.wrapping_mul(8).wrapping_add(bytes[i] - b'0');
                            } else {
                                break;
                            }
                        }
                        out.push(val);
                    }
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    out.push(b')');
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    (String::from_utf8_lossy(&out).into_owned(), i)
}

pub(crate) fn extract_text_from_pdf_stream(stream: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while i < stream.len() {
        if stream[i] == b'(' {
            let (txt, next) = parse_pdf_literal_string(stream, i + 1);
            if !txt.is_empty() {
                if !out.is_empty() && !out.ends_with(['\n', ' ']) {
                    out.push(' ');
                }
                out.push_str(&txt);
            }
            i = next;
            continue;
        }
        if stream[i] == b'T' && i + 1 < stream.len() && matches!(stream[i + 1], b'*' | b'D' | b'd') {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    out.trim().to_string()
}

pub(crate) fn extract_pdf_pages_text(pdf_bytes: &[u8]) -> Vec<String> {
    let mut pages = Vec::new();
    let mut pos = 0usize;
    let needle = b"stream";
    let end_needle = b"endstream";
    let mut total_decoded = 0u64;

    while let Some(rel) = pdf_bytes[pos..]
        .windows(needle.len())
        .position(|w| w == needle)
    {
        let kw_pos = pos + rel;
        let dict_start = kw_pos.saturating_sub(256);
        let dict_slice = &pdf_bytes[dict_start..kw_pos];
        let is_flate = dict_slice
            .windows(b"FlateDecode".len())
            .any(|w| w == b"FlateDecode");

        let mut data_start = kw_pos + needle.len();
        if pdf_bytes.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if pdf_bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            pos = kw_pos + needle.len();
            continue;
        }

        let Some(end_rel) = pdf_bytes[data_start..]
            .windows(end_needle.len())
            .position(|w| w == end_needle)
        else {
            break;
        };
        let raw_stream = pdf_bytes[data_start..data_start + end_rel].trim_ascii_end();

        let decoded: Vec<u8> = if is_flate {
            let cap = MAX_ARCHIVE_TOTAL_BYTES.saturating_sub(total_decoded);
            let mut dec = Vec::new();
            if ZlibDecoder::new(raw_stream)
                .take(cap.saturating_add(1))
                .read_to_end(&mut dec)
                .is_ok()
                && dec.len() as u64 <= cap
            {
                total_decoded = total_decoded.saturating_add(dec.len() as u64);
                dec
            } else {
                Vec::new()
            }
        } else {
            raw_stream.to_vec()
        };

        if decoded.windows(2).any(|w| w == b"BT") && decoded.windows(2).any(|w| w == b"Tj" || w == b"TJ")
        {
            let text = extract_text_from_pdf_stream(&decoded);
            if !text.is_empty() {
                pages.push(text);
            }
        }
        pos = data_start + end_rel + end_needle.len();
    }
    pages
}

pub(crate) fn extract_docx_paragraphs(docx_bytes: &[u8]) -> Result<Vec<(u8, String)>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(docx_bytes)).map_err(|e| format!("Invalid DOCX archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("DOCX exceeds archive entry cap".to_string());
    }
    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let xml = read_zip_entry_capped(&mut archive, "word/document.xml", &mut budget)?;
    let mut rdr = XmlReader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let mut paras = Vec::new();
    let mut in_p = false;
    let mut in_t = false;
    let mut heading_level = 0u8;
    let mut cur_text = String::new();

    loop {
        match rdr.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                b"p" => {
                    in_p = true;
                    heading_level = 0;
                    cur_text.clear();
                }
                b"t" if in_p => in_t = true,
                b"pStyle" if in_p => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == b"val" {
                            let val = String::from_utf8_lossy(&attr.value).to_ascii_lowercase();
                            if val.contains("heading1") || val == "title" {
                                heading_level = 1;
                            } else if val.contains("heading2") {
                                heading_level = 2;
                            } else if val.contains("heading3") {
                                heading_level = 3;
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) if in_p && local_name(e.name().as_ref()) == b"pStyle" => {
                for attr in e.attributes().flatten() {
                    if local_name(attr.key.as_ref()) == b"val" {
                        let val = String::from_utf8_lossy(&attr.value).to_ascii_lowercase();
                        if val.contains("heading1") || val == "title" {
                            heading_level = 1;
                        } else if val.contains("heading2") {
                            heading_level = 2;
                        } else if val.contains("heading3") {
                            heading_level = 3;
                        }
                    }
                }
            }
            Ok(Event::Text(t)) if in_t => {
                if let Ok(s) = t.unescape() {
                    cur_text.push_str(&s);
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"t" => in_t = false,
                b"p" if in_p => {
                    in_p = false;
                    let trimmed = cur_text.trim().to_string();
                    if !trimmed.is_empty() {
                        paras.push((heading_level, trimmed));
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Invalid DOCX XML: {e}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(paras)
}

pub(crate) fn extract_pptx_slides(pptx_bytes: &[u8]) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(pptx_bytes)).map_err(|e| format!("Invalid PPTX archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("PPTX exceeds archive entry cap".to_string());
    }
    let mut slide_names: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        let name = archive
            .by_index(i)
            .map_err(|e| format!("Invalid PPTX entry: {e}"))?
            .name()
            .to_string();
        if let Some(rest) = name.strip_prefix("ppt/slides/slide").and_then(|s| s.strip_suffix(".xml"))
        {
            let num = rest.parse::<usize>().unwrap_or(i);
            slide_names.push((num, name));
        }
    }
    slide_names.sort_by_key(|(n, _)| *n);

    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let mut slides = Vec::new();
    for (idx, (_, name)) in slide_names.into_iter().enumerate() {
        let xml = read_zip_entry_capped(&mut archive, &name, &mut budget)?;
        let mut rdr = XmlReader::from_reader(xml.as_slice());
        let mut buf = Vec::new();
        let mut paras: Vec<String> = Vec::new();
        let mut in_p = false;
        let mut in_t = false;
        let mut cur = String::new();
        loop {
            match rdr.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                    b"p" => {
                        in_p = true;
                        cur.clear();
                    }
                    b"t" if in_p => in_t = true,
                    _ => {}
                },
                Ok(Event::Text(t)) if in_t => {
                    if let Ok(s) = t.unescape() {
                        cur.push_str(&s);
                    }
                }
                Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                    b"t" => in_t = false,
                    b"p" if in_p => {
                        in_p = false;
                        let trimmed = cur.trim().to_string();
                        if !trimmed.is_empty() {
                            paras.push(trimmed);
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
        let title = if paras.is_empty() {
            format!("Slide {}", idx + 1)
        } else {
            paras.remove(0)
        };
        slides.push((title, paras));
    }
    Ok(slides)
}

pub(crate) fn strip_html_blocks(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        let rem_l = &lower[i..];
        if rem_l.starts_with("<script") || rem_l.starts_with("<style") {
            let close_tag = if rem_l.starts_with("<script") {
                "</script>"
            } else {
                "</style>"
            };
            if let Some(end_rel) = rem_l.find(close_tag) {
                i += end_rel + close_tag.len();
                continue;
            }
            break;
        }
        if rem_l.starts_with('<') {
            if let Some(gt) = rem_l.find('>') {
                let tag = &rem_l[..=gt];
                if tag.starts_with("<br")
                    || tag.starts_with("</p")
                    || tag.starts_with("<p")
                    || tag.starts_with("<div")
                    || tag.starts_with("</div")
                    || tag.starts_with("<h")
                    || tag.starts_with("</h")
                    || tag.starts_with("<li")
                {
                    out.push('\n');
                }
                i += gt + 1;
                continue;
            }
        }
        let Some(ch) = raw[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

pub(crate) fn extract_epub_text(content: &[u8]) -> Result<String, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(content)).map_err(|e| format!("Invalid EPUB archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("EPUB exceeds archive entry cap".to_string());
    }
    let mut html_files = Vec::new();
    for i in 0..archive.len() {
        let name = archive
            .by_index(i)
            .map_err(|e| format!("Invalid EPUB entry: {e}"))?
            .name()
            .to_string();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm") {
            html_files.push(name);
        }
    }
    html_files.sort();
    let mut budget = MAX_ARCHIVE_TOTAL_BYTES;
    let mut parts = Vec::new();
    for name in html_files {
        let bytes = read_zip_entry_capped(&mut archive, &name, &mut budget)?;
        let raw = String::from_utf8_lossy(&bytes);
        let stripped = strip_html_blocks(&raw);
        let collapsed: Vec<&str> = stripped
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if !collapsed.is_empty() {
            parts.push(collapsed.join("\n"));
        }
    }
    Ok(parts.join("\n\n"))
}

pub(crate) fn extract_rtf_text(content: &[u8]) -> String {
    // Byte-oriented scanner so malformed \'XX escapes or backslash + UTF-8 bytes cannot panic.
    let bytes = content;
    let mut out_bytes: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut skip_depth: Option<usize> = None;

    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                let next = bytes[i];
                if next == b'*' {
                    if skip_depth.is_none() {
                        skip_depth = Some(depth);
                    }
                    i += 1;
                } else if next == b'\'' {
                    if i + 2 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit() {
                        if skip_depth.is_none() {
                            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                                if let Ok(val) = u8::from_str_radix(hex, 16) {
                                    let mut ch_buf = [0u8; 4];
                                    let s = (val as char).encode_utf8(&mut ch_buf);
                                    out_bytes.extend_from_slice(s.as_bytes());
                                }
                            }
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                } else if matches!(next, b'\\' | b'{' | b'}') {
                    if skip_depth.is_none() {
                        out_bytes.push(next);
                    }
                    i += 1;
                } else if next.is_ascii_alphabetic() {
                    let word_start = i;
                    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = std::str::from_utf8(&bytes[word_start..i]).unwrap_or("");
                    let num_start = i;
                    if i < bytes.len() && bytes[i] == b'-' {
                        i += 1;
                    }
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    let num_str = std::str::from_utf8(&bytes[num_start..i]).unwrap_or("");
                    if i < bytes.len() && bytes[i] == b' ' {
                        i += 1;
                    }
                    if skip_depth.is_none() {
                        match word {
                            "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header"
                            | "footer" => {
                                skip_depth = Some(depth);
                            }
                            "par" | "pard" | "line" => out_bytes.push(b'\n'),
                            "tab" => out_bytes.push(b'\t'),
                            "u" => {
                                if let Ok(code) = num_str.parse::<i32>() {
                                    let cp = if code < 0 { code + 65536 } else { code } as u32;
                                    if let Some(ch) = char::from_u32(cp) {
                                        let mut ch_buf = [0u8; 4];
                                        let s = ch.encode_utf8(&mut ch_buf);
                                        out_bytes.extend_from_slice(s.as_bytes());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    i += 1;
                }
            }
            b'\r' | b'\n' => i += 1,
            b => {
                if skip_depth.is_none() {
                    out_bytes.push(b);
                }
                i += 1;
            }
        }
    }
    let decoded = String::from_utf8_lossy(&out_bytes);
    decoded
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

