//! Knowledge Vault filesystem CRUD, fast search, snapshots, Keep notes, tags, daily notes,
//! templates, pure-Rust HTML/PDF export, Markdown/ZIP/ENEX import, and offline Ollama RAG fallback.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zip::ZipArchive;

use crate::config::{atomic_write, safe_filename, safe_resolve};
use crate::system::AppState;

const ALLOWED_NOTE_EXTS: &[&str] = &[".md", ".txt"];
const SNAPSHOT_DIR_NAME: &str = ".snapshots";
const MAX_SNAPSHOTS_PER_NOTE: usize = 10;
const MAX_FORM_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMPORT_BYTES: usize = 25 * 1024 * 1024;
const MAX_IMPORT_FOLDER_BYTES: usize = 4 * 1024;
const MAX_NOTE_READ_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ZIP_ENTRY_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ZIP_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 500;
const KEEP_FILE_NAME: &str = "keep_notes.json";

static SNAPSHOT_LOCK: Mutex<()> = Mutex::new(());

/// Vault tree entry matching `frontend/src/api/types.rs` (`VaultItem`).
#[derive(Debug, Clone, Serialize)]
pub struct VaultItem {
    #[serde(rename = "type")]
    pub item_type: &'static str,
    pub name: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<VaultItem>>,
}

/// Google Keep-style quick note matching `frontend/src/api/types.rs` (`KeepNote`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeepNote {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_keep_color")]
    pub color: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub updated_at: String,
}

fn default_keep_color() -> String {
    "default".to_string()
}

struct TemplateDef {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    body: &'static str,
}

const BUILTIN_TEMPLATES: &[TemplateDef] = &[
    TemplateDef {
        id: "meeting",
        name: "Meeting Notes",
        description: "Agenda, attendees, discussion points, and action items",
        body: "---\ntags: [meeting]\ndate: {{date}}\n---\n\n# {{title}}\n\n**Date:** {{date}}\n**Attendees:** \n\n## Agenda\n- \n\n## Notes\n- \n\n## Action Items\n- [ ] \n",
    },
    TemplateDef {
        id: "project",
        name: "Project Brief",
        description: "Goal, scope, milestones, and risks",
        body: "---\ntags: [project]\ndate: {{date}}\n---\n\n# {{title}}\n\n## Objective\n\n## Scope & Deliverables\n- \n\n## Milestones\n- [ ] Phase 1 — \n- [ ] Phase 2 — \n\n## Open Questions\n- \n",
    },
    TemplateDef {
        id: "checklist",
        name: "Daily Checklist",
        description: "Priorities, tasks, and end-of-day wrap-up",
        body: "---\ntags: [checklist, daily]\ndate: {{date}}\n---\n\n# {{title}}\n\n## Top Priorities\n- [ ] \n- [ ] \n\n## Tasks\n- [ ] \n\n## Wrap-Up\n- \n",
    },
    TemplateDef {
        id: "research",
        name: "Research Summary",
        description: "Source notes, key findings, and references",
        body: "---\ntags: [research]\ndate: {{date}}\n---\n\n# {{title}}\n\n## Key Question\n\n## Findings\n- \n\n## Sources\n- \n",
    },
];

#[derive(Debug, Deserialize)]
pub struct VaultPathQuery {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct VaultSearchQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default = "default_search_limit")]
    pub limit: usize,
}

fn default_search_limit() -> usize {
    25
}

#[derive(Debug, Deserialize)]
pub struct VaultExportQuery {
    pub path: String,
    #[serde(default = "default_export_fmt")]
    pub format: String,
}

fn default_export_fmt() -> String {
    "html".to_string()
}

fn err_response(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

fn is_note_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ALLOWED_NOTE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn has_hidden_segment(rel: &str) -> bool {
    rel.replace('\\', "/")
        .split('/')
        .any(|seg| seg.starts_with('.') && seg != ".")
}

fn normalize_note_path(raw: &str) -> Result<String, StatusCode> {
    let normalized = raw.replace('\\', "/").trim().trim_start_matches('/').to_string();
    if normalized.is_empty() || has_hidden_segment(&normalized) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if is_note_name(&normalized) {
        Ok(normalized)
    } else {
        Ok(format!("{normalized}.md"))
    }
}

fn normalize_folder_path(raw: &str) -> Result<String, StatusCode> {
    let cleaned = raw.replace('\\', "/").trim().trim_matches('/').to_string();
    if cleaned.is_empty() || has_hidden_segment(&cleaned) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(cleaned)
}

fn vault_and_config_dirs(state: &AppState) -> Result<(PathBuf, PathBuf), StatusCode> {
    let guard = state
        .inner
        .dirs
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((guard.vault.clone(), guard.config_home.clone()))
}

/// Pure-Rust UTC calendar conversion (Howard Hinnant `civil_from_days`).
pub(crate) fn utc_now_parts() -> (i64, u32, u32, u32, u32, u32, u32) {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = dur.as_secs() as i64;
    let micros = dur.subsec_micros();
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400) as u32;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if m <= 2 { y + 1 } else { y };

    let hour = secs_of_day / 3_600;
    let min = (secs_of_day % 3_600) / 60;
    let sec = secs_of_day % 60;
    (year, m, d, hour, min, sec, micros)
}

pub(crate) fn utc_date_today() -> String {
    let (y, m, d, _, _, _, _) = utc_now_parts();
    format!("{y:04}-{m:02}-{d:02}")
}

pub(crate) fn utc_timestamp_display() -> String {
    let (y, m, d, hh, mm, ss, _) = utc_now_parts();
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")
}

fn is_valid_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b[..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Parses text fields from either `multipart/form-data` or `application/x-www-form-urlencoded`.
async fn extract_form_fields(req: Request, state: &AppState) -> Result<HashMap<String, String>, StatusCode> {
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut fields = HashMap::new();
    if content_type.starts_with("multipart/form-data") {
        let mut mp = Multipart::from_request(req, state)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let mut total_bytes = 0usize;
        while let Some(field) = mp.next_field().await.map_err(|_| StatusCode::BAD_REQUEST)? {
            let Some(name) = field.name().map(str::to_string) else {
                continue;
            };
            let bytes = field.bytes().await.map_err(|_| StatusCode::BAD_REQUEST)?;
            total_bytes = total_bytes.saturating_add(bytes.len());
            if total_bytes > MAX_FORM_BODY_BYTES {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            fields.insert(name, text);
        }
        return Ok(fields);
    }

    let body: Bytes = axum::body::to_bytes(req.into_body(), MAX_FORM_BODY_BYTES)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let raw = std::str::from_utf8(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode_form_component(k_raw);
        let val = decode_form_component(v_raw);
        fields.insert(key, val);
    }
    Ok(fields)
}

fn decode_form_component(s: &str) -> String {
    let with_spaces = s.replace('+', " ");
    percent_decode_str(&with_spaces).decode_utf8_lossy().into_owned()
}

fn scan_vault_dir(dir: &Path, rel_prefix: &str) -> Vec<VaultItem> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs_found: Vec<(String, PathBuf, String)> = Vec::new();
    let mut files_found: Vec<(String, String)> = Vec::new();

    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let item_rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        if ft.is_dir() {
            dirs_found.push((name, entry.path(), item_rel));
        } else if ft.is_file() && is_note_name(&name) {
            files_found.push((name, item_rel));
        }
    }

    dirs_found.sort_by_key(|a| a.0.to_ascii_lowercase());
    files_found.sort_by_key(|a| a.0.to_ascii_lowercase());

    let mut out = Vec::with_capacity(dirs_found.len() + files_found.len());
    for (name, path, item_rel) in dirs_found {
        let children = scan_vault_dir(&path, &item_rel);
        out.push(VaultItem {
            item_type: "folder",
            name,
            path: item_rel,
            children: Some(children),
        });
    }
    for (name, item_rel) in files_found {
        out.push(VaultItem {
            item_type: "file",
            name,
            path: item_rel,
            children: None,
        });
    }
    out
}

/// Iteratively collects all non-hidden `.md`/`.txt` note files as `(abs_path, rel_posix, name)`.
fn collect_note_files(vault_dir: &Path) -> Vec<(PathBuf, String, String)> {
    let mut out = Vec::new();
    if !vault_dir.exists() {
        return out;
    }
    let mut stack: Vec<(PathBuf, String)> = vec![(vault_dir.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if ft.is_dir() {
                stack.push((entry.path(), rel));
            } else if ft.is_file() && is_note_name(&name) {
                out.push((entry.path(), rel, name));
            }
        }
    }
    out
}

fn snapshot_dir_for(vault_dir: &Path, clean_path: &str) -> Result<PathBuf, StatusCode> {
    safe_resolve(vault_dir, &format!("{SNAPSHOT_DIR_NAME}/{clean_path}"))
}

fn save_snapshot_if_changed(vault_dir: &Path, target: &Path, clean_path: &str, new_content: &str) {
    if !target.exists() || !target.is_file() {
        return;
    }
    let Ok(bytes) = fs::read(target) else {
        return;
    };
    let prev = String::from_utf8_lossy(&bytes);
    if prev.is_empty() || prev == new_content {
        return;
    }
    let Ok(_guard) = SNAPSHOT_LOCK.lock() else {
        return;
    };
    let Ok(snap_dir) = snapshot_dir_for(vault_dir, clean_path) else {
        return;
    };
    if fs::create_dir_all(&snap_dir).is_err() {
        return;
    }
    let (y, m, d, hh, mm, ss, us) = utc_now_parts();
    let base_stem = format!("{y:04}{m:02}{d:02}_{hh:02}{mm:02}{ss:02}_{us:06}");
    let mut snap_file = snap_dir.join(format!("{base_stem}.bak"));
    let mut suffix = 1u32;
    while snap_file.exists() {
        snap_file = snap_dir.join(format!("{base_stem}_{suffix}.bak"));
        suffix += 1;
    }
    let _ = atomic_write(&snap_file, prev.as_bytes());

    if let Ok(entries) = fs::read_dir(&snap_dir) {
        let mut snaps: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.ends_with(".bak").then(|| (name, e.path()))
            })
            .collect();
        if snaps.len() > MAX_SNAPSHOTS_PER_NOTE {
            snaps.sort_by(|a, b| a.0.cmp(&b.0));
            let drop_count = snaps.len() - MAX_SNAPSHOTS_PER_NOTE;
            for (_, old_path) in snaps.into_iter().take(drop_count) {
                let _ = fs::remove_file(old_path);
            }
        }
    }
}

fn write_vault_note_sync(vault_dir: &Path, raw_path: &str, content: &str) -> Result<String, StatusCode> {
    let clean_path = normalize_note_path(raw_path)?;
    let target = safe_resolve(vault_dir, &clean_path)?;
    save_snapshot_if_changed(vault_dir, &target, &clean_path, content);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    atomic_write(&target, content.as_bytes()).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(clean_path)
}

fn read_vault_note_sync(vault_dir: &Path, raw_path: &str) -> Result<(String, String), StatusCode> {
    let normalized = raw_path.replace('\\', "/");
    if normalized.trim().is_empty() || has_hidden_segment(&normalized) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let target = safe_resolve(vault_dir, &normalized)?;
    let meta = fs::metadata(&target).map_err(|_| StatusCode::NOT_FOUND)?;
    if !meta.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    if meta.len() > MAX_NOTE_READ_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let file = fs::File::open(&target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut bytes = Vec::with_capacity(meta.len().min(65_536) as usize);
    file.take(MAX_NOTE_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if bytes.len() as u64 > MAX_NOTE_READ_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok((normalized, String::from_utf8_lossy(&bytes).into_owned()))
}

fn find_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    let first = n[0];
    let mut i = 0;
    let limit = h.len() - n.len();
    while i <= limit {
        if h[i].to_ascii_lowercase() == first {
            let mut matched = true;
            for j in 1..n.len() {
                if h[i + j].to_ascii_lowercase() != n[j] {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn build_snippet(text: &str, match_pos: Option<(usize, usize)>) -> String {
    let compact = |slice: &str| -> String {
        slice
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let snippet = if let Some((idx, len)) = match_pos {
        let start = floor_char_boundary(text, idx.saturating_sub(35));
        let end = ceil_char_boundary(text, idx.saturating_add(len + 85));
        let mut s = compact(&text[start..end]);
        if start > 0 {
            s.insert(0, '…');
        }
        if end < text.len() {
            s.push('…');
        }
        s
    } else {
        let end = ceil_char_boundary(text, 120);
        compact(&text[..end])
    };
    if snippet.is_empty() {
        "(empty note)".to_string()
    } else {
        snippet
    }
}

fn search_vault_notes_sync(vault_dir: &Path, query: &str, limit: usize) -> Vec<Value> {
    let q_trimmed = query.trim();
    if q_trimmed.is_empty() || !vault_dir.exists() {
        return Vec::new();
    }
    let q_lower = q_trimmed.to_lowercase();
    let q_is_ascii = q_lower.is_ascii();
    let capped_limit = limit.clamp(1, 50);

    let mut hits: Vec<(u8, String, Value)> = Vec::new();
    for (abs_path, rel_posix, name) in collect_note_files(vault_dir) {
        let Ok(bytes) = fs::read(&abs_path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);

        let name_match = if q_is_ascii && rel_posix.is_ascii() {
            find_ascii_ci(&rel_posix, &q_lower).is_some()
        } else {
            rel_posix.to_lowercase().contains(&q_lower)
        };

        let body_match = if q_is_ascii {
            find_ascii_ci(&text, &q_lower).map(|idx| (idx, q_lower.len()))
        } else {
            let lowered = text.to_lowercase();
            lowered.find(&q_lower).map(|idx| (idx, q_lower.len()))
        };

        if !name_match && body_match.is_none() {
            continue;
        }
        // Only compute snippet on matching notes; for Unicode fallback offsets use safe bounds.
        let safe_pos = body_match.map(|(idx, len)| {
            if idx <= text.len() && text.is_char_boundary(idx) {
                (idx, len)
            } else {
                (0, 0)
            }
        });
        let rank = if name_match { 0 } else { 1 };
        let sort_key = rel_posix.to_ascii_lowercase();
        let snippet = build_snippet(&text, safe_pos);
        hits.push((
            rank,
            sort_key,
            json!({
                "path": rel_posix,
                "name": name,
                "snippet": snippet,
            }),
        ));
    }

    hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.into_iter().take(capped_limit).map(|(_, _, v)| v).collect()
}

/// Strips optional leading YAML frontmatter block (`---\n...\n---\n`), returning `(frontmatter, body)`.
fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let after_open = if let Some(rest) = text.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = text.strip_prefix("---\n") {
        rest
    } else {
        return (None, text);
    };

    let mut pos = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" {
            let fm = &after_open[..pos];
            let body = &after_open[pos + line.len()..];
            return (Some(fm), body);
        }
        pos += line.len();
    }
    if after_open[pos..].trim() == "---" {
        return (Some(&after_open[..pos]), "");
    }
    (None, text)
}

fn clean_tag_token(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '#'))
        .to_ascii_lowercase()
}

fn extract_tags(text: &str, out: &mut HashSet<String>) {
    if let (Some(fm), _) = split_frontmatter(text) {
        let mut in_tags_list = false;
        for line in fm.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed
                .strip_prefix("tags:")
                .or_else(|| trimmed.strip_prefix("Tags:"))
                .or_else(|| trimmed.strip_prefix("TAGS:"))
            {
                let rest = rest.trim().trim_matches(|c| c == '[' || c == ']');
                if rest.is_empty() {
                    in_tags_list = true;
                } else {
                    in_tags_list = false;
                    for part in rest.split(',') {
                        let cleaned = clean_tag_token(part);
                        if !cleaned.is_empty() {
                            out.insert(cleaned);
                        }
                    }
                }
            } else if in_tags_list {
                if let Some(item) = trimmed.strip_prefix("- ") {
                    let cleaned = clean_tag_token(item);
                    if !cleaned.is_empty() && !cleaned.contains(' ') {
                        out.insert(cleaned);
                    }
                } else {
                    in_tags_list = false;
                }
            }
        }
    }

    // Inline #tag scanner matching (?:^|\s)#([A-Za-z][A-Za-z0-9_-]{1,39})\b
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let preceded_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
            if preceded_ok && i + 2 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
                let start = i + 1;
                let mut end = start + 1;
                while end < bytes.len()
                    && (end - start) < 40
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'_'
                        || bytes[end] == b'-')
                {
                    end += 1;
                }
                let boundary_ok = end == bytes.len()
                    || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                if (end - start) >= 2 && boundary_ok {
                    out.insert(text[start..end].to_ascii_lowercase());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

fn format_snapshot_ts(stem: &str) -> String {
    // Expected: YYYYMMDD_HHMMSS_ffffff (optional _seq suffix)
    if stem.len() >= 15 && stem.as_bytes()[8] == b'_' {
        let s = stem;
        if s[..8].bytes().all(|b| b.is_ascii_digit())
            && s[9..15].bytes().all(|b| b.is_ascii_digit())
        {
            return format!(
                "{}-{}-{} {}:{}:{} UTC",
                &s[0..4],
                &s[4..6],
                &s[6..8],
                &s[9..11],
                &s[11..13],
                &s[13..15]
            );
        }
    }
    stem.to_string()
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn is_safe_link_url(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || trimmed.starts_with('#')
        || trimmed.starts_with('/')
}

fn render_inline_md(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'`' => {
                if let Some(rel) = input[i + 1..].find('`') {
                    out.push_str("<code>");
                    out.push_str(&escape_html(&input[i + 1..i + 1 + rel]));
                    out.push_str("</code>");
                    i += rel + 2;
                    continue;
                }
            }
            b'*' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                if let Some(rel) = input[i + 2..].find("**") {
                    out.push_str("<strong>");
                    out.push_str(&render_inline_md(&input[i + 2..i + 2 + rel]));
                    out.push_str("</strong>");
                    i += rel + 4;
                    continue;
                }
            }
            b'*' => {
                if let Some(rel) = input[i + 1..].find('*') {
                    if rel > 0 {
                        out.push_str("<em>");
                        out.push_str(&render_inline_md(&input[i + 1..i + 1 + rel]));
                        out.push_str("</em>");
                        i += rel + 2;
                        continue;
                    }
                }
            }
            b'[' if i + 1 < bytes.len() && bytes[i + 1] == b'[' => {
                if let Some(rel) = input[i + 2..].find("]]") {
                    let target = &input[i + 2..i + 2 + rel];
                    out.push_str("<span class=\"wikilink\">");
                    out.push_str(&escape_html(target));
                    out.push_str("</span>");
                    i += rel + 4;
                    continue;
                }
            }
            b'[' => {
                if let Some(close_bracket) = input[i + 1..].find("](") {
                    let label_end = i + 1 + close_bracket;
                    if let Some(close_paren) = input[label_end + 2..].find(')') {
                        let label = &input[i + 1..label_end];
                        let url = &input[label_end + 2..label_end + 2 + close_paren];
                        if is_safe_link_url(url) {
                            out.push_str("<a href=\"");
                            out.push_str(&escape_html(url.trim()));
                            out.push_str("\">");
                            out.push_str(&render_inline_md(label));
                            out.push_str("</a>");
                            i = label_end + 2 + close_paren + 1;
                            continue;
                        }
                    }
                }
            }
            _ => {}
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
        i += ch.len_utf8();
    }
    out
}

fn split_table_row(line: &str) -> Vec<&str> {
    let trimmed = line.trim().trim_matches('|');
    trimmed.split('|').map(str::trim).collect()
}

fn is_table_separator(line: &str) -> bool {
    let cols = split_table_row(line);
    !cols.is_empty()
        && cols.iter().all(|c| {
            let t = c.trim();
            !t.is_empty() && t.chars().all(|ch| matches!(ch, '-' | ':' | ' ')) && t.contains('-')
        })
}

fn is_ordered_list_item(trimmed: &str) -> Option<&str> {
    let dot_idx = trimmed.find(". ")?;
    if dot_idx > 0 && trimmed[..dot_idx].bytes().all(|b| b.is_ascii_digit()) {
        Some(&trimmed[dot_idx + 2..])
    } else {
        None
    }
}

/// Pure-Rust Markdown-to-HTML converter supporting headings, fences, tables, lists, checkboxes, quotes, and inline styles.
pub(crate) fn markdown_to_html(md: &str) -> String {
    let lines: Vec<&str> = md.lines().collect();
    let mut out = String::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if let Some(after_fence) = trimmed.strip_prefix("```") {
            let lang = after_fence.trim();
            if lang.is_empty() {
                out.push_str("<pre><code>");
            } else {
                out.push_str(&format!("<pre><code class=\"language-{}\">", escape_html(lang)));
            }
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                out.push_str(&escape_html(lines[i]));
                out.push('\n');
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            out.push_str("</code></pre>\n");
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }
        if trimmed.starts_with('#') {
            let level = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&level) && trimmed.as_bytes().get(level) == Some(&b' ') {
                let text = &trimmed[level + 1..];
                out.push_str(&format!("<h{level}>{}</h{level}>\n", render_inline_md(text)));
                i += 1;
                continue;
            }
        }
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let headers = split_table_row(trimmed);
            out.push_str("<table><thead><tr>");
            for h in headers {
                out.push_str(&format!("<th>{}</th>", render_inline_md(h)));
            }
            out.push_str("</tr></thead><tbody>");
            i += 2;
            while i < lines.len() && lines[i].trim().contains('|') && !lines[i].trim().is_empty() {
                let cells = split_table_row(lines[i]);
                out.push_str("<tr>");
                for c in cells {
                    out.push_str(&format!("<td>{}</td>", render_inline_md(c)));
                }
                out.push_str("</tr>");
                i += 1;
            }
            out.push_str("</tbody></table>\n");
            continue;
        }
        if trimmed.starts_with('>') {
            out.push_str("<blockquote>");
            let mut first = true;
            while i < lines.len() && lines[i].trim().starts_with('>') {
                if !first {
                    out.push_str("<br>");
                }
                first = false;
                let quote_txt = lines[i].trim().trim_start_matches('>').trim_start();
                out.push_str(&render_inline_md(quote_txt));
                i += 1;
            }
            out.push_str("</blockquote>\n");
            continue;
        }
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            out.push_str("<ul>");
            while i < lines.len() {
                let t = lines[i].trim();
                let item = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "));
                let Some(item_body) = item else { break };
                if let Some(rest) = item_body.strip_prefix("[x] ").or_else(|| item_body.strip_prefix("[X] ")) {
                    out.push_str(&format!(
                        "<li><input type=\"checkbox\" checked disabled> {}</li>",
                        render_inline_md(rest)
                    ));
                } else if let Some(rest) = item_body.strip_prefix("[ ] ") {
                    out.push_str(&format!(
                        "<li><input type=\"checkbox\" disabled> {}</li>",
                        render_inline_md(rest)
                    ));
                } else {
                    out.push_str(&format!("<li>{}</li>", render_inline_md(item_body)));
                }
                i += 1;
            }
            out.push_str("</ul>\n");
            continue;
        }
        if is_ordered_list_item(trimmed).is_some() {
            out.push_str("<ol>");
            while i < lines.len() {
                let Some(item_body) = is_ordered_list_item(lines[i].trim()) else {
                    break;
                };
                out.push_str(&format!("<li>{}</li>", render_inline_md(item_body)));
                i += 1;
            }
            out.push_str("</ol>\n");
            continue;
        }

        out.push_str("<p>");
        let mut first = true;
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with("```")
                || t.starts_with('>')
                || t.starts_with("- ")
                || t.starts_with("* ")
                || is_ordered_list_item(t).is_some()
                || (t.starts_with('#')
                    && t.bytes().take_while(|&b| b == b'#').count() <= 6
                    && t.as_bytes().get(t.bytes().take_while(|&b| b == b'#').count()) == Some(&b' '))
            {
                break;
            }
            if !first {
                out.push_str("<br>");
            }
            first = false;
            out.push_str(&render_inline_md(t));
            i += 1;
        }
        out.push_str("</p>\n");
    }
    out
}

fn sanitize_pdf_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '—' | '–' => out.push('-'),
            '…' => out.push_str("..."),
            '•' => out.push('*'),
            '‘' | '’' => out.push('\''),
            '“' | '”' => out.push('"'),
            '\t' => out.push_str("    "),
            ' '..='~' => out.push(ch),
            _ => out.push('?'),
        }
    }
    out
}

fn escape_pdf_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(ch),
        }
    }
    out
}

fn wrap_pdf_line(text: &str, max_cols: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            if word.len() <= max_cols {
                current.push_str(word);
            } else {
                let mut rest = word;
                while rest.len() > max_cols {
                    lines.push(rest[..max_cols].to_string());
                    rest = &rest[max_cols..];
                }
                current.push_str(rest);
            }
        } else if current.len() + 1 + word.len() <= max_cols {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Pure-Rust multi-page `%PDF-1.4` exporter using Type1 Helvetica / Helvetica-Bold fonts.
pub(crate) fn render_note_pdf(title: &str, body_md: &str) -> Vec<u8> {
    // Styled line: (is_bold, font_size, line_height, text)
    let mut styled_lines: Vec<(bool, u32, u32, String)> = Vec::new();
    styled_lines.push((true, 16, 24, sanitize_pdf_ascii(title)));
    styled_lines.push((false, 10, 12, String::new()));

    for raw in body_md.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            styled_lines.push((false, 10, 10, String::new()));
            continue;
        }
        if trimmed.starts_with('#') {
            let level = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&level) && trimmed.as_bytes().get(level) == Some(&b' ') {
                let heading = sanitize_pdf_ascii(&trimmed[level + 1..]);
                let font_size = if level == 1 { 14 } else { 12 };
                for wl in wrap_pdf_line(&heading, 68) {
                    styled_lines.push((true, font_size, font_size + 6, wl));
                }
                continue;
            }
        }
        let clean = sanitize_pdf_ascii(trimmed);
        for wl in wrap_pdf_line(&clean, 86) {
            styled_lines.push((false, 10, 14, wl));
        }
    }

    // Paginate on A4 (595 x 842 pt) with 48pt top/bottom margins.
    const PAGE_W: u32 = 595;
    const PAGE_H: u32 = 842;
    const MARGIN_X: u32 = 48;
    const START_Y: i32 = 794;
    const MIN_Y: i32 = 48;

    let mut pages: Vec<String> = Vec::new();
    let mut cur_stream = String::new();
    let mut y = START_Y;
    for (bold, size, line_h, text) in styled_lines {
        if y - (line_h as i32) < MIN_Y && !cur_stream.is_empty() {
            pages.push(cur_stream);
            cur_stream = String::new();
            y = START_Y;
        }
        if !text.is_empty() {
            let font_ref = if bold { "/F2" } else { "/F1" };
            cur_stream.push_str(&format!(
                "BT {font_ref} {size} Tf {MARGIN_X} {y} Td ({}) Tj ET\n",
                escape_pdf_literal(&text)
            ));
        }
        y -= line_h as i32;
    }
    if !cur_stream.is_empty() || pages.is_empty() {
        pages.push(cur_stream);
    }

    let mut objects: Vec<Vec<u8>> = Vec::new();
    // 1: Catalog, 2: Pages, 3: Helvetica, 4: Helvetica-Bold
    objects.push(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec());
    let mut kids = String::new();
    for i in 0..pages.len() {
        kids.push_str(&format!("{} 0 R ", 5 + i * 2));
    }
    objects.push(
        format!(
            "2 0 obj\n<< /Type /Pages /Kids [ {kids}] /Count {} >>\nendobj\n",
            pages.len()
        )
        .into_bytes(),
    );
    objects.push(
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
    );
    objects.push(
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>\nendobj\n".to_vec(),
    );

    for (i, stream) in pages.iter().enumerate() {
        let page_id = 5 + i * 2;
        let content_id = page_id + 1;
        objects.push(
            format!(
                "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
            )
            .into_bytes(),
        );
        objects.push(
            format!(
                "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}endstream\nendobj\n",
                stream.len()
            )
            .into_bytes(),
        );
    }

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj);
    }
    let xref_start = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_start}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

fn sanitize_download_stem(path: &str) -> String {
    let raw_stem = Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note");
    let cleaned: String = raw_stem
        .chars()
        .filter(|&c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed.to_string()
    }
}

fn strip_notion_uuid(segment: &str) -> String {
    let (stem, ext) = match segment.rfind('.') {
        Some(idx) if idx > 0 => (&segment[..idx], &segment[idx..]),
        _ => (segment, ""),
    };
    let b = stem.as_bytes();
    if b.len() > 33 {
        let sep = b[b.len() - 33];
        let tail = &b[b.len() - 32..];
        if sep.is_ascii_whitespace() && tail.iter().all(u8::is_ascii_hexdigit) {
            let trimmed = stem[..b.len() - 33].trim();
            if !trimmed.is_empty() {
                return format!("{trimmed}{ext}");
            }
        }
    }
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed.to_string()
    }
}

fn decode_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            if semi <= 12 {
                let entity = &after[..semi];
                let decoded = match entity {
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "amp" => Some('&'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    e if e.starts_with("#x") || e.starts_with("#X") => {
                        u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32)
                    }
                    e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn extract_xml_tag<'a>(src: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut pos = 0;
    while let Some(rel) = src[pos..].find(&open) {
        let idx = pos + rel;
        let after_name = src.as_bytes().get(idx + open.len()).copied();
        if matches!(after_name, Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n')) {
            let gt_rel = src[idx..].find('>')?;
            let content_start = idx + gt_rel + 1;
            let end_rel = src[content_start..].find(&close)?;
            return Some(&src[content_start..content_start + end_rel]);
        }
        pos = idx + open.len();
    }
    None
}

fn extract_all_xml_tags<'a>(src: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else { break };
        out.push(&after[..end]);
        rest = &after[end + close.len()..];
    }
    out
}

fn enml_to_markdown(raw_content: &str) -> String {
    let decoded_source = if let Some(cdata_start) = raw_content.find("<![CDATA[") {
        let inner = &raw_content[cdata_start + 9..];
        inner
            .rfind("]]>")
            .map(|end| &inner[..end])
            .unwrap_or(inner)
            .to_string()
    } else {
        decode_xml_entities(raw_content)
    };

    // Pass 1: convert structural HTML/ENML tags to Markdown newlines/bullets, stripping all other tags.
    let mut stripped = String::with_capacity(decoded_source.len());
    let mut rest = decoded_source.as_str();
    while let Some(lt) = rest.find('<') {
        stripped.push_str(&rest[..lt]);
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            break;
        };
        let tag_inner = after_lt[..gt].trim().to_ascii_lowercase();
        if tag_inner.starts_with("br") {
            stripped.push('\n');
        } else if tag_inner.starts_with("li") && !tag_inner.starts_with("link") {
            stripped.push_str("- ");
        } else if tag_inner == "/p"
            || tag_inner == "/div"
            || tag_inner == "/li"
            || (tag_inner.starts_with("/h")
                && tag_inner.len() == 3
                && tag_inner.as_bytes()[2].is_ascii_digit())
        {
            stripped.push('\n');
        }
        rest = &after_lt[gt + 1..];
    }
    stripped.push_str(rest);
    decode_xml_entities(&stripped).trim().to_string()
}

fn slugify_filename(title: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            out.push(ch);
            last_sep = false;
        } else if ch == ' ' {
            out.push(' ');
            last_sep = false;
        } else if !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    let cleaned = out.trim().trim_matches('_');
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

fn slugify_underscore(title: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            out.push(ch);
            last_sep = false;
        } else if !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    let cleaned = out.trim_matches('_');
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

// ============================================================================
// Route Handlers
// ============================================================================

/// `GET /api/vault/list`: returns nested `Vec<VaultItem>`, skipping hidden directories (`.snapshots`, `.vault_meta`).
pub async fn list_vault(State(state): State<AppState>) -> Result<Json<Vec<VaultItem>>, StatusCode> {
    let (vault_dir, _) = vault_and_config_dirs(&state)?;
    let tree = tokio::task::spawn_blocking(move || {
        if !vault_dir.exists() {
            Vec::new()
        } else {
            scan_vault_dir(&vault_dir, "")
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(tree))
}

/// `GET /api/vault/read?path=...`: reads UTF-8 note content safely (`400` traversal, `404` missing).
pub async fn read_vault(
    State(state): State<AppState>,
    Query(query): Query<VaultPathQuery>,
) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    match read_vault_note_sync(&vault_dir, &query.path) {
        Ok((path, content)) => Json(json!({ "path": path, "content": content })).into_response(),
        Err(StatusCode::NOT_FOUND) => err_response(StatusCode::NOT_FOUND, "Note not found"),
        Err(code) => err_response(code, "Invalid vault path"),
    }
}

/// `POST /api/vault/create`: creates a folder or `.md`/`.txt` note (multipart or urlencoded).
pub async fn create_vault(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let Some(raw_path) = fields.get("path").map(String::as_str) else {
        return err_response(StatusCode::BAD_REQUEST, "path is required");
    };
    let content = fields.get("content").map(String::as_str).unwrap_or("");
    let item_type = fields.get("type").map(String::as_str).unwrap_or("file");

    let created_res = if item_type == "folder" {
        normalize_folder_path(raw_path).and_then(|clean| {
            let target = safe_resolve(&vault_dir, &clean)?;
            fs::create_dir_all(&target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            Ok(clean)
        })
    } else {
        normalize_note_path(raw_path).and_then(|clean| {
            let target = safe_resolve(&vault_dir, &clean)?;
            if target.exists() {
                return Err(StatusCode::CONFLICT);
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            }
            atomic_write(&target, content.as_bytes()).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            Ok(clean)
        })
    };

    match created_res {
        Ok(clean) => {
            state.emit_event("vault.updated", json!({ "path": clean, "action": "create" }));
            Json(json!({ "success": true, "path": clean })).into_response()
        }
        Err(StatusCode::CONFLICT) => err_response(StatusCode::CONFLICT, "Note already exists"),
        Err(code) => err_response(code, "Failed to create vault item"),
    }
}

/// `POST /api/vault/write`: saves a pre-overwrite snapshot, writes atomically, emits `vault.updated`.
pub async fn write_vault(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let Some(raw_path) = fields.get("path").map(String::as_str) else {
        return err_response(StatusCode::BAD_REQUEST, "path is required");
    };
    let content = fields.get("content").map(String::as_str).unwrap_or("");

    match write_vault_note_sync(&vault_dir, raw_path, content) {
        Ok(clean) => {
            state.emit_event("vault.updated", json!({ "path": clean, "action": "write" }));
            Json(json!({ "success": true, "path": clean })).into_response()
        }
        Err(code) => err_response(code, "Failed to write vault note"),
    }
}

/// `POST /api/vault/rename`: moves/renames a note or folder safely inside `dirs.vault`.
pub async fn rename_vault(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let (Some(old_raw), Some(new_raw)) = (
        fields.get("oldPath").map(String::as_str),
        fields.get("newPath").map(String::as_str),
    ) else {
        return err_response(StatusCode::BAD_REQUEST, "oldPath and newPath are required");
    };

    let result = (|| -> Result<String, StatusCode> {
        let old_clean = old_raw.replace('\\', "/").trim().trim_matches('/').to_string();
        if old_clean.is_empty() || has_hidden_segment(&old_clean) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let old_target = safe_resolve(&vault_dir, &old_clean)?;
        if !old_target.exists() {
            return Err(StatusCode::NOT_FOUND);
        }
        let new_clean = if old_target.is_dir() {
            normalize_folder_path(new_raw)?
        } else {
            normalize_note_path(new_raw)?
        };
        let new_target = safe_resolve(&vault_dir, &new_clean)?;
        if new_target.exists() {
            return Err(StatusCode::CONFLICT);
        }
        if let Some(parent) = new_target.parent() {
            fs::create_dir_all(parent).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        fs::rename(&old_target, &new_target).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(new_clean)
    })();

    match result {
        Ok(new_clean) => {
            state.emit_event("vault.updated", json!({ "path": new_clean, "action": "rename" }));
            Json(json!({ "success": true, "path": new_clean })).into_response()
        }
        Err(StatusCode::NOT_FOUND) => err_response(StatusCode::NOT_FOUND, "Source item not found"),
        Err(StatusCode::CONFLICT) => err_response(StatusCode::CONFLICT, "Target already exists"),
        Err(code) => err_response(code, "Rename failed"),
    }
}

/// `POST /api/vault/delete`: deletes a note or folder safely inside `dirs.vault`.
pub async fn delete_vault(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let Some(raw_path) = fields.get("path").map(String::as_str) else {
        return err_response(StatusCode::BAD_REQUEST, "path is required");
    };

    let clean = raw_path.replace('\\', "/").trim().trim_matches('/').to_string();
    if clean.is_empty() || has_hidden_segment(&clean) {
        return err_response(StatusCode::BAD_REQUEST, "Invalid vault path");
    }
    let target = match safe_resolve(&vault_dir, &clean) {
        Ok(t) => t,
        Err(code) => return err_response(code, "Invalid vault path"),
    };
    if !target.exists() {
        return err_response(StatusCode::NOT_FOUND, "Item not found");
    }
    let res = if target.is_dir() {
        fs::remove_dir_all(&target)
    } else {
        fs::remove_file(&target)
    };
    if res.is_err() {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "Delete failed");
    }
    state.emit_event("vault.updated", json!({ "path": clean, "action": "delete" }));
    Json(json!({ "success": true })).into_response()
}

/// `GET /api/vault/search?q=...&limit=...`: fast iterative case-insensitive search across `.md`/`.txt` notes.
pub async fn search_vault(
    State(state): State<AppState>,
    Query(query): Query<VaultSearchQuery>,
) -> Result<Json<Value>, StatusCode> {
    let (vault_dir, _) = vault_and_config_dirs(&state)?;
    let q = query.q;
    let limit = query.limit;
    let results = tokio::task::spawn_blocking(move || search_vault_notes_sync(&vault_dir, &q, limit))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "results": results })))
}

/// `GET /api/vault/snapshots?path=...`: lists `.bak` snapshots newest-first for a note.
pub async fn list_snapshots(
    State(state): State<AppState>,
    Query(query): Query<VaultPathQuery>,
) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let clean = match normalize_note_path(&query.path) {
        Ok(c) => c,
        Err(code) => return err_response(code, "Invalid vault path"),
    };
    if safe_resolve(&vault_dir, &clean).is_err() {
        return err_response(StatusCode::BAD_REQUEST, "Invalid vault path");
    }
    let Ok(snap_dir) = snapshot_dir_for(&vault_dir, &clean) else {
        return err_response(StatusCode::BAD_REQUEST, "Invalid snapshot path");
    };
    if !snap_dir.exists() || !snap_dir.is_dir() {
        return Json(json!({ "snapshots": [] })).into_response();
    }

    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(&snap_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.ends_with(".bak").then(|| (name, e.path()))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0));

    let mut items = Vec::with_capacity(entries.len());
    for (id, path) in entries {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let end = ceil_char_boundary(&text, 120);
        let preview = text[..end]
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let stem = id.strip_suffix(".bak").unwrap_or(&id);
        items.push(json!({
            "id": id,
            "created_at": format_snapshot_ts(stem),
            "size": meta.len(),
            "preview": if preview.is_empty() { "(empty)".to_string() } else { preview },
        }));
    }
    Json(json!({ "snapshots": items })).into_response()
}

/// `POST /api/vault/snapshots/restore`: restores a `.bak` snapshot atomically into the target note.
pub async fn restore_snapshot(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let (Some(raw_path), Some(snap_id)) = (
        fields.get("path").map(String::as_str),
        fields.get("snapId").map(String::as_str),
    ) else {
        return err_response(StatusCode::BAD_REQUEST, "path and snapId are required");
    };
    let clean = match normalize_note_path(raw_path) {
        Ok(c) => c,
        Err(code) => return err_response(code, "Invalid vault path"),
    };
    let safe_id = match safe_filename(snap_id) {
        Ok(id) if id.ends_with(".bak") => id,
        _ => return err_response(StatusCode::BAD_REQUEST, "Invalid snapshot ID"),
    };
    let Ok(snap_dir) = snapshot_dir_for(&vault_dir, &clean) else {
        return err_response(StatusCode::BAD_REQUEST, "Invalid snapshot path");
    };
    let Ok(snap_file) = safe_resolve(&snap_dir, &safe_id) else {
        return err_response(StatusCode::BAD_REQUEST, "Invalid snapshot ID");
    };
    if !snap_file.exists() || !snap_file.is_file() {
        return err_response(StatusCode::NOT_FOUND, "Snapshot not found");
    }
    let Ok(bytes) = fs::read(&snap_file) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to read snapshot");
    };
    let restored = String::from_utf8_lossy(&bytes).into_owned();
    if write_vault_note_sync(&vault_dir, &clean, &restored).is_err() {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to restore snapshot");
    }
    state.emit_event("vault.updated", json!({ "path": clean, "action": "restore" }));
    Json(json!({ "success": true, "path": clean, "content": restored })).into_response()
}

/// `GET /api/vault/keep`: reads persisted Keep notes from `<config_home>/keep_notes.json`.
pub async fn get_keep_notes(State(state): State<AppState>) -> Result<Json<Vec<KeepNote>>, StatusCode> {
    let (_, config_home) = vault_and_config_dirs(&state)?;
    let path = config_home.join(KEEP_FILE_NAME);
    let notes = fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<KeepNote>>(&raw).ok())
        .unwrap_or_default();
    Ok(Json(notes))
}

/// `POST /api/vault/keep`: persists Keep notes atomically to `<config_home>/keep_notes.json`.
pub async fn save_keep_notes(
    State(state): State<AppState>,
    Json(notes): Json<Vec<KeepNote>>,
) -> Result<Json<Value>, StatusCode> {
    let (_, config_home) = vault_and_config_dirs(&state)?;
    let body = serde_json::to_string_pretty(&notes).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    atomic_write(&config_home.join(KEEP_FILE_NAME), body.as_bytes())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    state.emit_event("vault.updated", json!({ "action": "keep" }));
    Ok(Json(json!({ "success": true, "notes": notes })))
}

/// `GET /api/vault/tags`: scans frontmatter and inline `#tag` tokens across all notes.
pub async fn list_tags(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let (vault_dir, _) = vault_and_config_dirs(&state)?;
    let tags = tokio::task::spawn_blocking(move || {
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        let mut per_note: HashSet<String> = HashSet::new();
        for (abs_path, rel_posix, _) in collect_note_files(&vault_dir) {
            let Ok(bytes) = fs::read(&abs_path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            per_note.clear();
            extract_tags(&text, &mut per_note);
            for tag in per_note.drain() {
                map.entry(tag).or_default().push(rel_posix.clone());
            }
        }
        let mut items: Vec<(String, Vec<String>)> = map.into_iter().collect();
        items.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
        items
            .into_iter()
            .map(|(tag, mut paths)| {
                paths.sort();
                json!({
                    "tag": tag,
                    "count": paths.len(),
                    "paths": paths,
                })
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "tags": tags })))
}

/// `POST /api/vault/daily`: idempotently opens or creates `Daily/YYYY-MM-DD.md` tagged `daily`.
pub async fn daily_note(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let requested = fields.get("date").map(|s| s.trim()).unwrap_or("");
    let date_str = if requested.is_empty() {
        utc_date_today()
    } else {
        requested.to_string()
    };
    if !is_valid_iso_date(&date_str) {
        return err_response(StatusCode::BAD_REQUEST, "Date must use YYYY-MM-DD format");
    }
    let rel_path = format!("Daily/{date_str}.md");
    let Ok(target) = safe_resolve(&vault_dir, &rel_path) else {
        return err_response(StatusCode::BAD_REQUEST, "Invalid daily note path");
    };
    let mut created = false;
    if !target.exists() {
        let template = format!(
            "---\ntags: [daily]\ndate: {date_str}\n---\n\n# Daily Note — {date_str}\n\n## Focus\n- [ ] \n\n## Log\n- \n"
        );
        if write_vault_note_sync(&vault_dir, &rel_path, &template).is_err() {
            return err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to create daily note");
        }
        created = true;
        state.emit_event("vault.daily_created", json!({ "path": rel_path }));
    }
    let Ok((_, content)) = read_vault_note_sync(&vault_dir, &rel_path) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to read daily note");
    };
    Json(json!({ "path": rel_path, "content": content, "created": created })).into_response()
}

/// `GET /api/vault/templates`: returns built-in Markdown templates.
pub async fn list_templates() -> Json<Value> {
    let templates: Vec<Value> = BUILTIN_TEMPLATES
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "description": t.description,
            })
        })
        .collect();
    Json(json!({ "templates": templates }))
}

/// `POST /api/vault/templates/apply`: creates a note from a built-in template with placeholder substitution.
pub async fn apply_template(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let Some(tpl_id) = fields.get("templateId").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return err_response(StatusCode::BAD_REQUEST, "templateId is required");
    };
    let Some(tpl) = BUILTIN_TEMPLATES.iter().find(|t| t.id == tpl_id) else {
        return err_response(StatusCode::NOT_FOUND, "Unknown template");
    };
    let clean_title = fields
        .get("title")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(tpl.name);
    let today = utc_date_today();
    let body = tpl
        .body
        .replace("{{title}}", clean_title)
        .replace("{{date}}", &today);
    let raw_path = fields
        .get("path")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}.md", slugify_underscore(clean_title, tpl.id)));

    match write_vault_note_sync(&vault_dir, &raw_path, &body) {
        Ok(saved_path) => {
            state.emit_event(
                "vault.template_applied",
                json!({ "path": saved_path, "template": tpl.id }),
            );
            Json(json!({ "success": true, "path": saved_path, "content": body })).into_response()
        }
        Err(code) => err_response(code, "Failed to apply template"),
    }
}

/// `GET /api/vault/export?path=...&format=html|pdf`: exports a note to standalone HTML or `%PDF-1.4`.
pub async fn export_vault(
    State(state): State<AppState>,
    Query(query): Query<VaultExportQuery>,
) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let (_, raw) = match read_vault_note_sync(&vault_dir, &query.path) {
        Ok(v) => v,
        Err(StatusCode::NOT_FOUND) => return err_response(StatusCode::NOT_FOUND, "Note not found"),
        Err(code) => return err_response(code, "Invalid vault path"),
    };
    let stem = sanitize_download_stem(&query.path);
    let (_, body_md) = split_frontmatter(&raw);
    let fmt = query.format.trim().to_ascii_lowercase();

    match fmt.as_str() {
        "html" => {
            let rendered = markdown_to_html(body_md);
            let html = format!(
                "<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'><title>{}</title>\
                 <style>body{{font-family:system-ui,-apple-system,sans-serif;max-width:760px;\
                 margin:36px auto;padding:0 20px;line-height:1.6;color:#111827;}}\
                 pre,code{{background:#f3f4f6;border-radius:4px;padding:2px 5px;}}\
                 pre{{padding:12px;overflow-x:auto;}}table{{border-collapse:collapse;width:100%;}}\
                 th,td{{border:1px solid #d1d5db;padding:6px 10px;text-align:left;}}</style>\
                 </head><body>{rendered}</body></html>",
                escape_html(&stem)
            );
            (
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{stem}.html\""),
                    ),
                ],
                html,
            )
                .into_response()
        }
        "pdf" => {
            let pdf_bytes = render_note_pdf(&stem, body_md);
            (
                [
                    (header::CONTENT_TYPE, "application/pdf".to_string()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{stem}.pdf\""),
                    ),
                ],
                pdf_bytes,
            )
                .into_response()
        }
        _ => err_response(StatusCode::BAD_REQUEST, "Supported export formats: html, pdf"),
    }
}

/// `POST /api/vault/import`: imports `.md`, `.txt`, Notion `.zip`, or Evernote `.enex` into a vault folder.
pub async fn import_vault(State(state): State<AppState>, mut mp: Multipart) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let mut file_name = String::new();
    let mut file_bytes: Vec<u8> = Vec::new();
    let mut folder = "Imported".to_string();

    loop {
        let mut field = match mp.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(_) => {
                return err_response(StatusCode::BAD_REQUEST, "Malformed multipart upload");
            }
        };
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            if let Some(fname) = field.file_name() {
                file_name = fname.to_string();
            }
            file_bytes.clear();
            loop {
                match field.chunk().await {
                    Ok(Some(chunk)) => {
                        if file_bytes.len().saturating_add(chunk.len()) > MAX_IMPORT_BYTES {
                            return err_response(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                "Import bundle exceeds 25 MiB limit",
                            );
                        }
                        file_bytes.extend_from_slice(&chunk);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        return err_response(StatusCode::BAD_REQUEST, "Failed to read uploaded file");
                    }
                }
            }
        } else if name == "folder" {
            let mut folder_buf = Vec::new();
            loop {
                match field.chunk().await {
                    Ok(Some(chunk)) => {
                        if folder_buf.len().saturating_add(chunk.len()) > MAX_IMPORT_FOLDER_BYTES {
                            return err_response(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                "Folder field exceeds 4 KiB limit",
                            );
                        }
                        folder_buf.extend_from_slice(&chunk);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        return err_response(StatusCode::BAD_REQUEST, "Failed to read folder field");
                    }
                }
            }
            let text = String::from_utf8_lossy(&folder_buf);
            let cleaned = text.replace('\\', "/").trim().trim_matches('/').to_string();
            if !cleaned.is_empty() && !has_hidden_segment(&cleaned) {
                folder = cleaned;
            }
        }
    }

    if file_name.is_empty() {
        return err_response(StatusCode::BAD_REQUEST, "Uploaded file is required");
    }

    let imported_res = tokio::task::spawn_blocking(move || -> Result<Vec<String>, (StatusCode, &'static str)> {
        let lower = file_name.to_ascii_lowercase();
        let mut imported = Vec::new();

        if lower.ends_with(".md") || lower.ends_with(".txt") {
            let safe_name = Path::new(&file_name)
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or((StatusCode::BAD_REQUEST, "Invalid filename"))?;
            let safe_seg = safe_filename(safe_name)
                .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid filename"))?;
            let text = String::from_utf8_lossy(&file_bytes);
            let saved = write_vault_note_sync(&vault_dir, &format!("{folder}/{safe_seg}"), &text)
                .map_err(|c| (c, "Failed to save imported note"))?;
            imported.push(saved);
        } else if lower.ends_with(".zip") {
            let mut archive = ZipArchive::new(Cursor::new(file_bytes))
                .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid ZIP archive"))?;
            let entry_count = archive.len().min(MAX_ZIP_ENTRIES);
            let mut total_extracted_bytes = 0u64;
            let mut created_targets: Vec<PathBuf> = Vec::new();
            for idx in 0..entry_count {
                let Ok(entry) = archive.by_index(idx) else {
                    continue;
                };
                if entry.is_dir() {
                    continue;
                }
                let inner = entry.name().replace('\\', "/").trim_start_matches('/').to_string();
                if !is_note_name(&inner) || has_hidden_segment(&inner) {
                    continue;
                }
                let cleaned_parts: Vec<String> = inner
                    .split('/')
                    .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                    .map(strip_notion_uuid)
                    .collect();
                if cleaned_parts.is_empty() {
                    continue;
                }
                let rel = cleaned_parts.join("/");
                let remaining = MAX_ZIP_TOTAL_BYTES.saturating_sub(total_extracted_bytes);
                let per_entry_cap = remaining.min(MAX_ZIP_ENTRY_BYTES);
                let mut limited = entry.take(per_entry_cap + 1);
                let mut buf = Vec::new();
                if limited.read_to_end(&mut buf).is_err() {
                    continue;
                }
                let read_len = buf.len() as u64;
                if read_len > per_entry_cap {
                    for created in created_targets {
                        let _ = fs::remove_file(created);
                    }
                    let msg = if per_entry_cap < MAX_ZIP_ENTRY_BYTES {
                        "ZIP extraction exceeds 50 MiB total limit"
                    } else {
                        "ZIP entry exceeds 10 MiB limit"
                    };
                    return Err((StatusCode::PAYLOAD_TOO_LARGE, msg));
                }
                total_extracted_bytes = total_extracted_bytes.saturating_add(read_len);
                let text = String::from_utf8_lossy(&buf);
                let raw_rel = format!("{folder}/{rel}");
                let existed_before = normalize_note_path(&raw_rel)
                    .and_then(|clean| safe_resolve(&vault_dir, &clean))
                    .map(|p| p.exists())
                    .unwrap_or(true);
                if let Ok(saved) = write_vault_note_sync(&vault_dir, &raw_rel, &text) {
                    // Only track newly created targets so an aborted ZIP never deletes pre-existing notes.
                    if !existed_before {
                        if let Ok(target) = safe_resolve(&vault_dir, &saved) {
                            created_targets.push(target);
                        }
                    }
                    imported.push(saved);
                }
            }
        } else if lower.ends_with(".enex") {
            let xml = String::from_utf8_lossy(&file_bytes);
            let mut rest = xml.as_ref();
            let mut idx = 1usize;
            while let Some(note_start) = rest.find("<note>") {
                let after = &rest[note_start + 6..];
                let Some(note_end) = after.find("</note>") else {
                    break;
                };
                let block = &after[..note_end];
                let title_raw = extract_xml_tag(block, "title").unwrap_or("");
                let title_txt = decode_xml_entities(title_raw).trim().to_string();
                let final_title = if title_txt.is_empty() {
                    format!("Evernote_Note_{idx}")
                } else {
                    title_txt
                };
                let tags: Vec<String> = extract_all_xml_tags(block, "tag")
                    .into_iter()
                    .map(|t| decode_xml_entities(t).trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
                let content_raw = extract_xml_tag(block, "content").unwrap_or("");
                let body_md = enml_to_markdown(content_raw);
                let frontmatter = if tags.is_empty() {
                    String::new()
                } else {
                    format!("---\ntags: [{}]\n---\n\n", tags.join(", "))
                };
                let full_md = format!("{frontmatter}# {final_title}\n\n{body_md}\n");
                let slug = slugify_filename(&final_title, &format!("note_{idx}"));
                if let Ok(saved) = write_vault_note_sync(&vault_dir, &format!("{folder}/{slug}.md"), &full_md) {
                    imported.push(saved);
                }
                idx += 1;
                rest = &after[note_end + 7..];
            }
        } else {
            return Err((
                StatusCode::BAD_REQUEST,
                "Supported import types: .md, .txt, .zip (Notion/Markdown), .enex (Evernote)",
            ));
        }
        Ok(imported)
    })
    .await;

    match imported_res {
        Ok(Ok(imported)) => {
            let count = imported.len();
            if count > 0 {
                state.emit_event("vault.imported", json!({ "count": count }));
            }
            Json(json!({ "success": true, "imported": imported, "count": count })).into_response()
        }
        Ok(Err((code, msg))) => err_response(code, msg),
        Err(_) => err_response(StatusCode::INTERNAL_SERVER_ERROR, "Import worker failed"),
    }
}

/// `POST /api/vault/ai/ask`: tries local Ollama (`2s` timeout), else returns offline extractive summary fallback.
pub async fn ask_ai(State(state): State<AppState>, req: Request) -> Response {
    let Ok((vault_dir, _)) = vault_and_config_dirs(&state) else {
        return err_response(StatusCode::INTERNAL_SERVER_ERROR, "State lock error");
    };
    let fields = match extract_form_fields(req, &state).await {
        Ok(f) => f,
        Err(code) => return err_response(code, "Invalid form payload"),
    };
    let prompt = fields.get("prompt").map(|s| s.trim()).unwrap_or("").to_string();
    if prompt.is_empty() {
        return err_response(StatusCode::BAD_REQUEST, "Prompt is required");
    }
    let note_path = fields.get("notePath").map(|s| s.trim()).unwrap_or("").to_string();
    let req_model = fields.get("model").map(|s| s.trim()).unwrap_or("").to_string();

    let (ollama_url, default_model) = state
        .inner
        .settings
        .read()
        .map(|s| {
            let url = if s.ollama_url.trim().is_empty() {
                "http://127.0.0.1:11434".to_string()
            } else {
                s.ollama_url.trim_end_matches('/').to_string()
            };
            let mdl = if s.ollama_model.trim().is_empty() {
                "llama3.2".to_string()
            } else {
                s.ollama_model.trim().to_string()
            };
            (url, mdl)
        })
        .unwrap_or_else(|_| ("http://127.0.0.1:11434".to_string(), "llama3.2".to_string()));
    let target_model = if req_model.is_empty() { default_model } else { req_model };

    let mut sources: Vec<String> = Vec::new();
    let mut context_chunks: Vec<String> = Vec::new();
    let mut excerpt_lines: Vec<String> = Vec::new();

    if !note_path.is_empty() {
        if let Ok((_, content)) = read_vault_note_sync(&vault_dir, &note_path) {
            let end = ceil_char_boundary(&content, 4000);
            let slice = &content[..end];
            sources.push(note_path.clone());
            context_chunks.push(format!("### Active Note ({note_path})\n{slice}"));
            for line in slice.lines().map(str::trim).filter(|l| !l.is_empty() && *l != "---").take(4) {
                excerpt_lines.push(line.to_string());
            }
        }
    }

    let search_hits = tokio::task::spawn_blocking({
        let vd = vault_dir.clone();
        let q = prompt.clone();
        move || search_vault_notes_sync(&vd, &q, 3)
    })
    .await
    .unwrap_or_default();

    for hit in search_hits {
        let Some(path) = hit.get("path").and_then(Value::as_str) else {
            continue;
        };
        let snippet = hit.get("snippet").and_then(Value::as_str).unwrap_or("");
        if !sources.iter().any(|s| s == path) {
            sources.push(path.to_string());
            context_chunks.push(format!("### {path}\n{snippet}"));
            if excerpt_lines.len() < 5 && !snippet.is_empty() {
                excerpt_lines.push(format!("{path}: {snippet}"));
            }
        }
    }

    let rag_prompt = format!(
        "You are a concise local Knowledge Vault assistant. Answer using the provided notes when relevant.\n\n{}\n\nQuestion: {prompt}",
        if context_chunks.is_empty() {
            "(No matching notes)".to_string()
        } else {
            context_chunks.join("\n\n")
        }
    );

    let endpoint = format!("{ollama_url}/api/generate");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build();
    if let Ok(http) = client {
        if let Ok(resp) = http
            .post(&endpoint)
            .json(&json!({
                "model": target_model,
                "prompt": rag_prompt,
                "stream": false,
            }))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<Value>().await {
                    let answer = data
                        .get("response")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    return Json(json!({
                        "available": true,
                        "model": target_model,
                        "answer": answer,
                        "sources": sources,
                    }))
                    .into_response();
                }
            }
        }
    }

    let fallback_answer = if excerpt_lines.is_empty() {
        format!(
            "Local Ollama is offline at {ollama_url}. No matching vault excerpts were found for \"{prompt}\"."
        )
    } else {
        format!(
            "Local Ollama is offline at {ollama_url}. Extractive summary from your notes:\n- {}",
            excerpt_lines.join("\n- ")
        )
    };
    Json(json!({
        "available": false,
        "model": target_model,
        "answer": fallback_answer,
        "sources": sources,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_extractor_handles_frontmatter_and_inline_without_headings() {
        let md = "---\ntags: [meeting, \"alpha\"]\ndate: 2026-12-13\n---\n\n# Weekly Sync\n\nFollow up on #backend-api and #rust_core.\n";
        let mut tags = HashSet::new();
        extract_tags(md, &mut tags);
        assert!(tags.contains("meeting"));
        assert!(tags.contains("alpha"));
        assert!(tags.contains("backend-api"));
        assert!(tags.contains("rust_core"));
        assert!(!tags.contains("weekly"));
    }

    #[test]
    fn markdown_renderer_escapes_html_and_blocks_javascript_links() {
        let html = markdown_to_html("# Title\n\n<script>alert(1)</script> [bad](javascript:alert(1)) [ok](https://example.com)\n");
        assert!(html.contains("<h1>Title</h1>"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("href=\"javascript:"));
        assert!(html.contains("href=\"https://example.com\""));
    }

    #[test]
    fn enex_parser_decodes_cdata_and_enml_structure() {
        let raw = "<![CDATA[<en-note><div>Line 1</div><p>Line &amp; 2</p><ul><li>Item A</li></ul></en-note>]]>";
        let md = enml_to_markdown(raw);
        assert!(md.contains("Line 1"));
        assert!(md.contains("Line & 2"));
        assert!(md.contains("- Item A"));
    }
}
