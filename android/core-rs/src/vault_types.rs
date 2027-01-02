//! Limits, data structs, built-in templates, path validators, and UTC date helpers
//! shared by ault.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::system::AppState;

pub(crate) const ALLOWED_NOTE_EXTS: &[&str] = &[".md", ".txt"];
pub(crate) const SNAPSHOT_DIR_NAME: &str = ".snapshots";
pub(crate) const MAX_SNAPSHOTS_PER_NOTE: usize = 10;
pub(crate) const MAX_FORM_BODY_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_IMPORT_BYTES: usize = 25 * 1024 * 1024;
pub(crate) const MAX_IMPORT_FOLDER_BYTES: usize = 4 * 1024;
pub(crate) const MAX_NOTE_READ_BYTES: u64 = 10 * 1024 * 1024;
pub(crate) const MAX_ZIP_ENTRY_BYTES: u64 = 10 * 1024 * 1024;
pub(crate) const MAX_ZIP_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
pub(crate) const MAX_ZIP_ENTRIES: usize = 500;
pub(crate) const KEEP_FILE_NAME: &str = "keep_notes.json";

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

pub(crate) fn default_keep_color() -> String {
    "default".to_string()
}

pub(crate) struct TemplateDef {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    body: &'static str,
}

pub(crate) const BUILTIN_TEMPLATES: &[TemplateDef] = &[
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

pub(crate) fn default_search_limit() -> usize {
    25
}

#[derive(Debug, Deserialize)]
pub struct VaultExportQuery {
    pub path: String,
    #[serde(default = "default_export_fmt")]
    pub format: String,
}

pub(crate) fn default_export_fmt() -> String {
    "html".to_string()
}

pub(crate) fn err_response(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

pub(crate) fn is_note_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ALLOWED_NOTE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

pub(crate) fn has_hidden_segment(rel: &str) -> bool {
    rel.replace('\\', "/")
        .split('/')
        .any(|seg| seg.starts_with('.') && seg != ".")
}

pub(crate) fn normalize_note_path(raw: &str) -> Result<String, StatusCode> {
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

pub(crate) fn normalize_folder_path(raw: &str) -> Result<String, StatusCode> {
    let cleaned = raw.replace('\\', "/").trim().trim_matches('/').to_string();
    if cleaned.is_empty() || has_hidden_segment(&cleaned) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(cleaned)
}

pub(crate) fn vault_and_config_dirs(state: &AppState) -> Result<(PathBuf, PathBuf), StatusCode> {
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

pub(crate) fn is_valid_iso_date(s: &str) -> bool {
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
