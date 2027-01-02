//! Sidecar subtitle discovery, language inference, character decoding, and SRT/ASS/SMI/LRC
//! to WebVTT conversion helpers shared by media.

use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;

pub(crate) const SUBTITLE_SIDECAR_EXTENSIONS: &[&str] = &["srt", "vtt", "ass", "ssa", "smi", "sami", "lrc"];
pub(crate) const SIDECAR_BOUNDARY_CHARS: &[char] = &[' ', '.', '_', '-', '(', '['];

pub(crate) fn name_stem_trimmed_lower(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

pub(crate) fn path_stem_trimmed_lower(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

pub(crate) fn subtitle_sidecar_extension(name: &str) -> Option<String> {
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    SUBTITLE_SIDECAR_EXTENSIONS
        .contains(&ext.as_str())
        .then_some(ext)
}

pub(crate) fn sidecar_stem_matches(media_stem: &str, sub_stem: &str) -> bool {
    if media_stem.is_empty() || sub_stem.is_empty() {
        return false;
    }
    if sub_stem == media_stem {
        return true;
    }
    let boundary_ok = |rest: &str| {
        rest.chars()
            .next()
            .map(|c| SIDECAR_BOUNDARY_CHARS.contains(&c))
            .unwrap_or(false)
    };
    if let Some(rest) = sub_stem.strip_prefix(media_stem) {
        if boundary_ok(rest) {
            return true;
        }
    }
    if let Some(rest) = media_stem.strip_prefix(sub_stem) {
        if boundary_ok(rest) {
            return true;
        }
    }
    false
}

pub(crate) fn subtitle_lang_alias(tok: &str) -> Option<&'static str> {
    match tok {
        "en" | "eng" | "english" => Some("en"),
        "hi" | "hin" | "hindi" => Some("hi"),
        "te" | "tel" | "telugu" => Some("te"),
        "ta" | "tam" | "tamil" => Some("ta"),
        "ml" | "mal" | "malayalam" => Some("ml"),
        "kn" | "kan" | "kannada" => Some("kn"),
        "mr" | "mar" | "marathi" => Some("mr"),
        "gu" | "guj" | "gujarati" => Some("gu"),
        "pa" | "pan" | "punjabi" => Some("pa"),
        "bn" | "ben" | "bengali" => Some("bn"),
        "ur" | "urd" | "urdu" => Some("ur"),
        "or" | "ori" | "odia" => Some("or"),
        "as" | "asm" | "assamese" => Some("as"),
        "ne" | "nep" | "nepali" => Some("ne"),
        "si" | "sin" | "sinhala" => Some("si"),
        "es" | "spa" | "spanish" => Some("es"),
        "fr" | "fre" | "fra" | "french" => Some("fr"),
        "de" | "ger" | "deu" | "german" => Some("de"),
        "it" | "ita" | "italian" => Some("it"),
        "pt" | "por" | "portuguese" => Some("pt"),
        "nl" | "dut" | "nld" | "dutch" => Some("nl"),
        "pl" | "pol" | "polish" => Some("pl"),
        "ru" | "rus" | "russian" => Some("ru"),
        "tr" | "tur" | "turkish" => Some("tr"),
        "ar" | "ara" | "arabic" => Some("ar"),
        "fa" | "per" | "fas" | "persian" => Some("fa"),
        "id" | "ind" | "indonesian" => Some("id"),
        "vi" | "vie" | "vietnamese" => Some("vi"),
        "th" | "tha" | "thai" => Some("th"),
        "ja" | "jpn" | "japanese" => Some("ja"),
        "ko" | "kor" | "korean" => Some("ko"),
        "zh" | "chi" | "zho" | "chinese" => Some("zh"),
        "und" => Some("und"),
        _ => None,
    }
}

/// Finds sidecar subtitle files matching the media filename in the same folder.
pub(crate) fn sidecar_subtitle_files(file_path: &Path) -> Vec<PathBuf> {
    let stem = path_stem_trimmed_lower(file_path);
    if stem.is_empty() {
        return Vec::new();
    }
    let Some(parent) = file_path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut media_resolved: Option<PathBuf> = None;
    let mut matches: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() || meta.file_type().is_symlink() {
            continue;
        }
        if subtitle_sidecar_extension(&name).is_none() {
            continue;
        }
        if let Ok(entry_resolved) = std::fs::canonicalize(&path) {
            let media = media_resolved
                .get_or_insert_with(|| std::fs::canonicalize(file_path).unwrap_or_default());
            if !media.as_os_str().is_empty() && media == &entry_resolved {
                continue;
            }
        }
        let sub_stem = path_stem_trimmed_lower(&path);
        if sidecar_stem_matches(&stem, &sub_stem) {
            matches.push(path);
        }
    }
    matches.sort_by(|a, b| {
        let an = a
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let bn = b
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let ar = a
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let br = b
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        an.cmp(&bn).then_with(|| ar.cmp(&br))
    });
    matches
}

pub(crate) fn infer_sidecar_language_from_names(media_name: &str, sub_name: &str) -> (String, String) {
    let stem = name_stem_trimmed_lower(media_name);
    let sub_stem = name_stem_trimmed_lower(sub_name);
    let remainder = sub_stem.strip_prefix(&stem).unwrap_or("");
    let mut lang = "und".to_string();
    for tok in remainder
        .split(|c: char| matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '[' | ']'))
        .filter(|t| !t.is_empty())
    {
        if let Some(mapped) = subtitle_lang_alias(tok) {
            lang = mapped.to_string();
            break;
        }
        if matches!(
            tok,
            "forced" | "sdh" | "cc" | "default" | "full" | "sub" | "subs" | "subtitle" | "subtitles"
        ) {
            continue;
        }
        if tok.chars().all(|c| c.is_alphabetic()) && (2..=3).contains(&tok.chars().count()) {
            lang = tok.to_string();
            break;
        }
    }
    (lang, sub_name.to_string())
}

pub(crate) fn infer_sidecar_language(file_path: &Path, sub_path: &Path) -> (String, String) {
    let media_name = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let sub_name = sub_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    infer_sidecar_language_from_names(media_name, sub_name)
}

pub(crate) fn cp1252_char(byte: u8) -> char {
    match byte {
        0x80 => '\u{20AC}',
        0x81 => '\u{0081}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8D => '\u{008D}',
        0x8E => '\u{017D}',
        0x8F => '\u{008F}',
        0x90 => '\u{0090}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9D => '\u{009D}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        b => b as char,
    }
}

pub(crate) fn decode_subtitle_bytes(raw: &[u8]) -> String {
    if raw.starts_with(&[0xFF, 0xFE]) || raw.starts_with(&[0xFE, 0xFF]) {
        let le = raw.starts_with(&[0xFF, 0xFE]);
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|pair| {
                if le {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(raw) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => raw.iter().map(|&b| cp1252_char(b)).collect(),
    }
}

pub(crate) fn fmt_vtt_ms(ms: u64) -> String {
    let ms = ms.max(0);
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

pub(crate) fn parse_fixed_digits(chars: &[char], pos: usize, count: usize) -> Option<u64> {
    if pos + count > chars.len() {
        return None;
    }
    let mut val = 0u64;
    for i in 0..count {
        let c = chars[pos + i];
        if !c.is_ascii_digit() {
            return None;
        }
        val = val * 10 + c.to_digit(10)? as u64;
    }
    Some(val)
}

pub(crate) fn match_srt_timestamp_at(chars: &[char], start: usize) -> Option<(usize, String)> {
    let mut i = start;
    let mut first_digits = 0usize;
    while i < chars.len() && first_digits < 2 && chars[i].is_ascii_digit() {
        i += 1;
        first_digits += 1;
    }
    if first_digits == 0 || i >= chars.len() || chars[i] != ':' {
        return None;
    }
    let first_val = chars[start..i]
        .iter()
        .collect::<String>()
        .parse::<u64>()
        .ok()?;
    let after = i + 1;
    let second = parse_fixed_digits(chars, after, 2)?;
    let next_pos = after + 2;
    if next_pos < chars.len() && chars[next_pos] == ':' {
        let after2 = next_pos + 1;
        if let Some(third) = parse_fixed_digits(chars, after2, 2) {
            let sep_pos = after2 + 2;
            if sep_pos < chars.len() && (chars[sep_pos] == ',' || chars[sep_pos] == '.') {
                if let Some(ms) = parse_fixed_digits(chars, sep_pos + 1, 3) {
                    let end = sep_pos + 4;
                    if end >= chars.len() || !chars[end].is_ascii_digit() {
                        return Some((
                            end - start,
                            format!("{first_val:02}:{second:02}:{third:02}.{ms:03}"),
                        ));
                    }
                }
            }
        }
    }
    let sep_pos = after + 2;
    if sep_pos < chars.len() && (chars[sep_pos] == ',' || chars[sep_pos] == '.') {
        if let Some(ms) = parse_fixed_digits(chars, sep_pos + 1, 3) {
            let end = sep_pos + 4;
            if end >= chars.len() || !chars[end].is_ascii_digit() {
                return Some((
                    end - start,
                    format!("00:{first_val:02}:{second:02}.{ms:03}"),
                ));
            }
        }
    }
    None
}

pub(crate) fn normalize_srt_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let prev_is_digit = i > 0 && chars[i - 1].is_ascii_digit();
        if !prev_is_digit {
            if let Some((consumed, formatted)) = match_srt_timestamp_at(&chars, i) {
                out.push_str(&formatted);
                i += consumed;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub(crate) fn srt_to_webvtt(raw: &str) -> String {
    let cleaned = raw.trim_start_matches('\u{feff}');
    let body = cleaned
        .split('\n')
        .map(|line| {
            if line.contains("-->") {
                normalize_srt_line(line)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("WEBVTT\n\n{}\n", body.trim())
}

pub(crate) fn ass_time_to_vtt(value: &str) -> Option<String> {
    let v = value.trim();
    let sep = v.rfind(|c| c == '.' || c == ':')?;
    let (left, frac) = v.split_at(sep);
    let frac = &frac[1..];
    if frac.is_empty() || frac.len() > 3 || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = left.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let hours_s = parts[0];
    let minutes_s = parts[1];
    let seconds_s = parts[2];
    if hours_s.is_empty() || !hours_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if minutes_s.len() != 2
        || seconds_s.len() != 2
        || !minutes_s.chars().all(|c| c.is_ascii_digit())
        || !seconds_s.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let hours: u64 = hours_s.parse().ok()?;
    let minutes: u64 = minutes_s.parse().ok()?;
    let seconds: u64 = seconds_s.parse().ok()?;
    let millis = format!("{frac:0<3}");
    Some(format!(
        "{hours:02}:{minutes:02}:{seconds:02}.{millis}"
    ))
}

pub(crate) fn strip_ass_override_tags(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            rest = &after[close + 1..];
        } else {
            out.push_str(&rest[open..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn ass_to_webvtt(raw: &str) -> String {
    let mut start_idx = 1usize;
    let mut end_idx = 2usize;
    let mut text_idx = 9usize;
    let mut num_fields = 10usize;
    let mut cues: Vec<String> = Vec::new();
    for line in raw.split('\n') {
        let stripped = line.trim();
        let lower = stripped.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("format:") {
            let cols: Vec<&str> = rest.split(',').map(|c| c.trim()).collect();
            if let (Some(s), Some(e), Some(t)) = (
                cols.iter().position(|c| *c == "start"),
                cols.iter().position(|c| *c == "end"),
                cols.iter().position(|c| *c == "text"),
            ) {
                start_idx = s;
                end_idx = e;
                text_idx = t;
                num_fields = cols.len().max(1);
            }
        } else if lower.starts_with("dialogue:") {
            let rest = &stripped[9..];
            let limit = num_fields.max(1);
            let parts: Vec<&str> = rest.splitn(limit, ',').collect();
            let needed = start_idx.max(end_idx).max(text_idx);
            if parts.len() <= needed {
                continue;
            }
            let Some(start_t) = ass_time_to_vtt(parts[start_idx]) else {
                continue;
            };
            let Some(end_t) = ass_time_to_vtt(parts[end_idx]) else {
                continue;
            };
            let text = strip_ass_override_tags(parts[text_idx])
                .replace("\\N", "\n")
                .replace("\\n", "\n")
                .replace("\\h", " ");
            let text = text.trim();
            if !text.is_empty() {
                cues.push(format!("{start_t} --> {end_t}\n{text}"));
            }
        }
    }
    if cues.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
    }
}

pub(crate) fn html_unescape_basic(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let mut decoded: Option<String> = None;
        let mut consumed = 0usize;
        if let Some(semi) = tail.find(';') {
            let ent = &tail[1..semi];
            let mapped = match ent {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                "nbsp" => Some("\u{00A0}".to_string()),
                _ => {
                    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    } else if let Some(dec) = ent.strip_prefix('#') {
                        dec.parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    } else {
                        None
                    }
                }
            };
            if let Some(val) = mapped {
                decoded = Some(val);
                consumed = semi + 1;
            }
        }
        if let Some(val) = decoded {
            out.push_str(&val);
            rest = &tail[consumed..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn smi_parse_start(tag: &str) -> Option<u64> {
    let lower = tag.to_ascii_lowercase();
    let idx = lower.find("start")?;
    let rest = lower[idx + 5..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest
        .strip_prefix('"')
        .or_else(|| rest.strip_prefix('\''))
        .unwrap_or(rest);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

pub(crate) fn smi_strip_markup(fragment: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while i < fragment.len() {
        if fragment.as_bytes()[i] == b'<' {
            if let Some(rel) = fragment[i..].find('>') {
                let end = i + rel + 1;
                let tag = fragment[i..end].to_ascii_lowercase();
                if tag.starts_with("<br")
                    && matches!(tag.as_bytes().get(3), Some(b'>') | Some(b' ') | Some(b'/'))
                {
                    out.push('\n');
                }
                i = end;
            } else {
                out.push_str(&fragment[i..]);
                break;
            }
        } else {
            let next = fragment[i..]
                .find('<')
                .map(|r| i + r)
                .unwrap_or(fragment.len());
            out.push_str(&fragment[i..next]);
            i = next;
        }
    }
    html_unescape_basic(&out).trim().to_string()
}

pub(crate) fn smi_to_webvtt(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let mut syncs: Vec<(u64, String)> = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel) = lower[pos..].find("<sync") else {
            break;
        };
        let abs = pos + rel;
        let Some(gt_rel) = raw[abs..].find('>') else {
            break;
        };
        let gt = abs + gt_rel;
        let start_ms = smi_parse_start(&raw[abs..gt]);
        let body_start = gt + 1;
        let next_sync = lower[body_start..]
            .find("<sync")
            .map(|r| body_start + r);
        let next_body = lower[body_start..]
            .find("</body>")
            .map(|r| body_start + r);
        let body_end = match (next_sync, next_body) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => raw.len(),
        };
        if let Some(ms) = start_ms {
            let text = smi_strip_markup(&raw[body_start..body_end]);
            syncs.push((ms, text));
        }
        if body_end >= raw.len() {
            break;
        }
        pos = body_end.max(abs + 1);
    }
    let mut cues: Vec<String> = Vec::new();
    for (i, (ms, text)) in syncs.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let mut end_ms = if i + 1 < syncs.len() {
            syncs[i + 1].0
        } else {
            ms.saturating_add(4000)
        };
        if end_ms <= *ms {
            end_ms = ms.saturating_add(500);
        }
        cues.push(format!(
            "{} --> {}\n{}",
            fmt_vtt_ms(*ms),
            fmt_vtt_ms(end_ms),
            text
        ));
    }
    if cues.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
    }
}

pub(crate) fn parse_lrc_tag_ms(tag: &str) -> Option<u64> {
    let (min_s, rest) = tag.split_once(':')?;
    if min_s.is_empty()
        || min_s.len() > 3
        || !min_s.chars().all(|c| c.is_ascii_digit())
        || rest.len() < 2
    {
        return None;
    }
    let sec_s = &rest[..2];
    if !sec_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let after = &rest[2..];
    let millis = if after.is_empty() {
        0u64
    } else {
        let mut chars = after.chars();
        let sep = chars.next()?;
        if sep != '.' && sep != ':' {
            return None;
        }
        let frac = &after[1..];
        if frac.is_empty()
            || frac.len() > 3
            || !frac.chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let val: u64 = frac.parse().ok()?;
        match frac.len() {
            1 => val * 100,
            2 => val * 10,
            _ => val,
        }
    };
    let minutes: u64 = min_s.parse().ok()?;
    let seconds: u64 = sec_s.parse().ok()?;
    Some(minutes * 60_000 + seconds * 1000 + millis)
}

pub(crate) fn parse_lrc_line(line: &str) -> (Vec<u64>, String) {
    let mut times: Vec<u64> = Vec::new();
    let mut text = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find(']') {
            if close > 0 {
                if let Some(ms) = parse_lrc_tag_ms(&after[..close]) {
                    times.push(ms);
                }
                rest = &after[close + 1..];
                continue;
            }
            text.push('[');
            rest = after;
        } else {
            text.push_str(&rest[open..]);
            rest = "";
            break;
        }
    }
    if !rest.is_empty() {
        text.push_str(rest);
    }
    (times, text.trim().to_string())
}

pub(crate) fn lrc_to_webvtt(raw: &str) -> String {
    let mut items: Vec<(u64, String)> = Vec::new();
    for line in raw.split('\n') {
        let (times, text) = parse_lrc_line(line);
        for ms in times {
            items.push((ms, text.clone()));
        }
    }
    items.sort_by_key(|item| item.0);
    let mut cues: Vec<String> = Vec::new();
    for (i, (ms, text)) in items.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let mut end_ms = if i + 1 < items.len() {
            items[i + 1].0
        } else {
            ms.saturating_add(4000)
        };
        if end_ms <= *ms {
            end_ms = ms.saturating_add(500).max(end_ms);
        }
        cues.push(format!(
            "{} --> {}\n{}",
            fmt_vtt_ms(*ms),
            fmt_vtt_ms(end_ms),
            text
        ));
    }
    if cues.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("WEBVTT\n\n{}\n", cues.join("\n\n"))
    }
}

pub(crate) fn vtt_starts_with_header(text: &str) -> bool {
    text.get(..6)
        .map(|prefix| prefix.eq_ignore_ascii_case("WEBVTT"))
        .unwrap_or(false)
}

pub(crate) const MAX_SUBTITLE_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) fn subtitle_bytes_to_webvtt(
    ext: &str,
    raw_bytes: &[u8],
) -> Result<String, (StatusCode, &'static str)> {
    if raw_bytes.len() as u64 > MAX_SUBTITLE_BYTES {
        return Err((StatusCode::BAD_REQUEST, "Subtitle file too large"));
    }
    let raw = decode_subtitle_bytes(raw_bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let stripped = raw.trim_start_matches(|c| c == '\u{feff}' || c == ' ' || c == '\t' || c == '\n');
    if ext == "vtt" || vtt_starts_with_header(stripped) {
        let body = stripped.trim();
        return Ok(if vtt_starts_with_header(body) {
            format!("{body}\n")
        } else {
            format!("WEBVTT\n\n{body}\n")
        });
    }
    match ext.as_str() {
        "srt" => Ok(srt_to_webvtt(&raw)),
        "ass" | "ssa" => Ok(ass_to_webvtt(&raw)),
        "smi" | "sami" => Ok(smi_to_webvtt(&raw)),
        "lrc" => Ok(lrc_to_webvtt(&raw)),
        _ => Err((StatusCode::BAD_REQUEST, "Unsupported external subtitle format")),
    }
}
