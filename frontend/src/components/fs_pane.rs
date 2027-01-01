//! File Manager pane model, per-folder preferences, folder comparison and pane renderer (Phase B).
//!
//! `files.rs` owns the top-level explorer component (tabs, sidebar, toolbar, shelf, jobs drawer and
//! modals); this module holds the shared state types plus everything needed to render one pane.

use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

use crate::api::types::{
    FsBatchRenameResponse, FsEntry, FsIndexStatus, FsJournalInfo, FsRoot, FsShelfConvertItem,
    FsShelfItem, FsShelfTransferResponse, FsJob,
};
use crate::api::ApiClient;
use crate::components::icons::{Icon, IconKind};
use crate::components::update_modal::{read_local_pref, write_local_pref};
use crate::path_display::{
    android_breadcrumb_prefix, friendly_segment_label, friendly_storage_path, raw_storage_input,
};

pub const DETAILS_ROW_H: f64 = 30.0;
pub const LIST_ROW_H: f64 = 38.0;
// Mobile rows show a second metadata line under the name, so they need extra height.
pub const DETAILS_ROW_H_MOBILE: f64 = 56.0;
pub const LIST_ROW_H_MOBILE: f64 = 56.0;
pub const ICON_CELL_W: f64 = 118.0;
pub const ICON_CELL_H: f64 = 108.0;
pub const OVERSCAN: usize = 8;
pub const PAGE_LIMIT: usize = 500;
pub const DEFAULT_COL_WIDTHS: [f64; 4] = [340.0, 110.0, 130.0, 170.0];
pub const MIN_COL_WIDTH: f64 = 72.0;
pub const MAX_COL_WIDTH: f64 = 900.0;
pub const MILLER_ROW_H: f64 = 30.0;
pub const MILLER_MAX_ANCESTORS: usize = 4;
const PREFS_KEY_PREFIX: &str = "fma.fs.view:";

// ---------------------------------------------------------------------------
// Small enums
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Details,
    List,
    Icons,
    Columns,
    Photos,
}

impl ViewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ViewMode::Details => "details",
            ViewMode::List => "list",
            ViewMode::Icons => "icons",
            ViewMode::Columns => "columns",
            ViewMode::Photos => "photos",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "list" => ViewMode::List,
            "icons" => ViewMode::Icons,
            "columns" => ViewMode::Columns,
            "photos" => ViewMode::Photos,
            _ => ViewMode::Details,
        }
    }
}

/// One side column in Miller (Columns) view: an ancestor listing or the selected folder preview.
#[derive(Clone, PartialEq)]
pub struct MillerColumn {
    pub path: String,
    pub entries: Vec<FsEntry>,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    None,
    Type,
    Modified,
}

impl GroupBy {
    pub fn as_str(self) -> &'static str {
        match self {
            GroupBy::None => "none",
            GroupBy::Type => "type",
            GroupBy::Modified => "modified",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "type" => GroupBy::Type,
            "modified" => GroupBy::Modified,
            _ => GroupBy::None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    Off,
    OnlyLeft,
    OnlyRight,
    Newer,
    SizeDiffers,
}

impl CompareMode {
    pub fn as_str(self) -> &'static str {
        match self {
            CompareMode::Off => "off",
            CompareMode::OnlyLeft => "only_left",
            CompareMode::OnlyRight => "only_right",
            CompareMode::Newer => "newer",
            CompareMode::SizeDiffers => "size_differs",
        }
    }
}

// ---------------------------------------------------------------------------
// Per-folder preferences (localStorage)
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ColumnPrefs {
    #[serde(default)]
    pub name: f64,
    #[serde(default)]
    pub size: f64,
    #[serde(default)]
    pub r#type: f64,
    #[serde(default)]
    pub modified: f64,
}

impl ColumnPrefs {
    fn to_widths(&self) -> [f64; 4] {
        let pick = |v: f64, def: f64| {
            if v.is_finite() && v >= MIN_COL_WIDTH {
                v.min(MAX_COL_WIDTH)
            } else {
                def
            }
        };
        [
            pick(self.name, DEFAULT_COL_WIDTHS[0]),
            pick(self.size, DEFAULT_COL_WIDTHS[1]),
            pick(self.r#type, DEFAULT_COL_WIDTHS[2]),
            pick(self.modified, DEFAULT_COL_WIDTHS[3]),
        ]
    }
}

#[derive(Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FolderPrefs {
    #[serde(default)]
    pub view_mode: String,
    #[serde(default)]
    pub sort_by: String,
    #[serde(default)]
    pub sort_order: String,
    #[serde(default)]
    pub group_by: String,
    #[serde(default)]
    pub columns: ColumnPrefs,
    #[serde(default)]
    pub show_hidden: bool,
}

pub fn prefs_key(path: &str) -> String {
    format!("{PREFS_KEY_PREFIX}{path}")
}

pub fn load_folder_prefs(path: &str) -> FolderPrefs {
    read_local_pref(&prefs_key(path))
        .and_then(|raw| serde_json::from_str::<FolderPrefs>(&raw).ok())
        .unwrap_or_default()
}

/// True when this folder already has its own persisted view preferences.
pub fn has_folder_prefs(path: &str) -> bool {
    read_local_pref(&prefs_key(path)).is_some()
}

pub fn save_folder_prefs(path: &str, prefs: &FolderPrefs) {
    if path.trim().is_empty() {
        return;
    }
    if let Ok(raw) = serde_json::to_string(prefs) {
        write_local_pref(&prefs_key(path), &raw);
    }
}

// ---------------------------------------------------------------------------
// Pane / tab / explorer state
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
pub struct Pane {
    pub id: u64,
    pub path: String,
    pub history: Vec<String>,
    pub history_idx: usize,
    pub address_input: String,
    pub entries: Vec<FsEntry>,
    pub total: usize,
    pub next_cursor: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub load_error: Option<String>,
    pub refresh_nonce: u32,
    pub list_seq: u64,
    pub sort_by: String,
    pub sort_order: String,
    pub show_hidden: bool,
    pub view_mode: ViewMode,
    pub group_by: GroupBy,
    pub col_widths: [f64; 4],
    pub selected: HashSet<String>,
    pub last_anchor: Option<usize>,
    pub scroll_top: f64,
    pub viewport_h: f64,
    pub viewport_w: f64,
    pub miller_parents: Vec<MillerColumn>,
    pub miller_preview: Option<MillerColumn>,
    pub miller_seq: u64,
    pub miller_preview_seq: u64,
    pub miller_scroll: f64,
    pub miller_vh: f64,
}

impl Pane {
    pub fn new(id: u64, path: &str) -> Self {
        let mut pane = Pane {
            id,
            path: path.to_string(),
            history: if path.trim().is_empty() {
                Vec::new()
            } else {
                vec![path.to_string()]
            },
            history_idx: 0,
            address_input: path.to_string(),
            entries: Vec::new(),
            total: 0,
            next_cursor: None,
            loading: false,
            loading_more: false,
            load_error: None,
            refresh_nonce: 0,
            list_seq: 0,
            sort_by: "name".to_string(),
            sort_order: "asc".to_string(),
            show_hidden: false,
            view_mode: ViewMode::Details,
            group_by: GroupBy::None,
            col_widths: DEFAULT_COL_WIDTHS,
            selected: HashSet::new(),
            last_anchor: None,
            scroll_top: 0.0,
            viewport_h: 520.0,
            viewport_w: 900.0,
            miller_parents: Vec::new(),
            miller_preview: None,
            miller_seq: 0,
            miller_preview_seq: 0,
            miller_scroll: 0.0,
            miller_vh: 480.0,
        };
        pane.apply_prefs();
        pane
    }

    pub fn apply_prefs(&mut self) {
        let prefs = load_folder_prefs(&self.path);
        self.view_mode = ViewMode::from_str(&prefs.view_mode);
        self.sort_by = match prefs.sort_by.as_str() {
            "name" | "size" | "type" | "modified" => prefs.sort_by.clone(),
            _ => "name".to_string(),
        };
        self.sort_order = match prefs.sort_order.as_str() {
            "desc" => "desc".to_string(),
            _ => "asc".to_string(),
        };
        self.group_by = GroupBy::from_str(&prefs.group_by);
        self.show_hidden = prefs.show_hidden;
        self.col_widths = prefs.columns.to_widths();
    }

    pub fn to_prefs(&self) -> FolderPrefs {
        FolderPrefs {
            view_mode: self.view_mode.as_str().to_string(),
            sort_by: self.sort_by.clone(),
            sort_order: self.sort_order.clone(),
            group_by: self.group_by.as_str().to_string(),
            columns: ColumnPrefs {
                name: self.col_widths[0],
                size: self.col_widths[1],
                r#type: self.col_widths[2],
                modified: self.col_widths[3],
            },
            show_hidden: self.show_hidden,
        }
    }

    pub fn persist(&self) {
        save_folder_prefs(&self.path, &self.to_prefs());
    }

    pub fn selected_paths(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    pub fn col_style(&self) -> String {
        format!(
            "grid-template-columns: {}px {}px {}px {}px;",
            self.col_widths[0], self.col_widths[1], self.col_widths[2], self.col_widths[3]
        )
    }
}

#[derive(Clone, PartialEq)]
pub struct Tab {
    pub id: u64,
    pub pinned: bool,
    pub panes: Vec<Pane>,
    pub active_pane: usize,
    pub split: bool,
    pub sync_nav: bool,
    pub compare_mode: CompareMode,
}

impl Tab {
    pub fn title(&self) -> String {
        let idx = self.active_pane.min(self.panes.len().saturating_sub(1));
        let path = self.panes.get(idx).map(|p| p.path.as_str()).unwrap_or("");
        if path.is_empty() {
            return "New Tab".to_string();
        }
        let trimmed = path.trim_end_matches(['/', '\\']);
        let last = trimmed.rsplit(['/', '\\']).find(|s| !s.is_empty());
        match last {
            Some(seg) if seg.len() >= 2 && seg.ends_with(':') => seg.to_string(),
            Some(seg) => seg.to_string(),
            None => path.to_string(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct ExplorerState {
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub next_id: u64,
    pub roots: Vec<FsRoot>,
    pub journal: FsJournalInfo,
    pub clipboard: Option<(Vec<String>, bool)>,
    pub shelf: Vec<FsShelfItem>,
    pub shelf_open: bool,
    pub jobs: Vec<FsJob>,
    pub jobs_active_count: usize,
    pub jobs_drawer_open: bool,
    pub quick_look: Option<FsEntry>,
    pub home_path: String,
    // Phase C: structured search + optional local filename index state
    pub search_query: String,
    pub search_results: Vec<FsEntry>,
    pub search_source: String,
    pub search_total: usize,
    pub search_truncated: bool,
    pub search_indexing: bool,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_open: bool,
    pub search_seq: u64,
    pub index_status: Option<FsIndexStatus>,
    pub index_busy: bool,
    pub index_error: Option<String>,
    pub folder_sizes: HashMap<String, u64>,
    pub folder_sizes_gen: u64,
}

impl Default for ExplorerState {
    fn default() -> Self {
        ExplorerState {
            tabs: Vec::new(),
            active_tab: 0,
            next_id: 1,
            roots: Vec::new(),
            journal: FsJournalInfo::default(),
            clipboard: None,
            shelf: Vec::new(),
            shelf_open: false,
            jobs: Vec::new(),
            jobs_active_count: 0,
            jobs_drawer_open: false,
            quick_look: None,
            home_path: String::new(),
            search_query: String::new(),
            search_results: Vec::new(),
            search_source: String::new(),
            search_total: 0,
            search_truncated: false,
            search_indexing: false,
            search_loading: false,
            search_error: None,
            search_open: false,
            search_seq: 0,
            index_status: None,
            index_busy: false,
            index_error: None,
            folder_sizes: HashMap::new(),
            folder_sizes_gen: 0,
        }
    }
}

impl ExplorerState {
    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_tab)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active_tab)
    }

    pub fn active_pane(&self) -> Option<&Pane> {
        let tab = self.active_tab()?;
        tab.panes.get(tab.active_pane)
    }

    pub fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        let tab = self.active_tab_mut()?;
        let idx = tab.active_pane;
        tab.panes.get_mut(idx)
    }

    pub fn find_pane_mut(&mut self, pane_id: u64) -> Option<&mut Pane> {
        for tab in self.tabs.iter_mut() {
            for pane in tab.panes.iter_mut() {
                if pane.id == pane_id {
                    return Some(pane);
                }
            }
        }
        None
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

// ---------------------------------------------------------------------------
// UI-only state (modals, batch rename, shelf controls, resize drag)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
pub enum ModalKind {
    NewFolder,
    Rename { path: String, current_name: String },
    Delete { paths: Vec<String>, permanent: bool },
}

#[derive(Clone, PartialEq)]
pub struct BatchState {
    pub paths: Vec<String>,
    pub pattern: String,
    pub find: String,
    pub replace: String,
    pub use_regex: bool,
    pub case: String,
    pub start: i64,
    pub step: i64,
    pub date: String,
    pub preview: Option<FsBatchRenameResponse>,
    pub preview_error: Option<String>,
    pub preview_seq: u64,
    pub previewing: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl BatchState {
    pub fn new(paths: Vec<String>) -> Self {
        BatchState {
            paths,
            pattern: "{name}".to_string(),
            find: String::new(),
            replace: String::new(),
            use_regex: false,
            case: "none".to_string(),
            start: 1,
            step: 1,
            date: String::new(),
            preview: None,
            preview_error: None,
            preview_seq: 0,
            previewing: false,
            busy: false,
            error: None,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct ResizeState {
    pub pane_id: u64,
    pub col: usize,
    pub start_x: f64,
    pub start_w: f64,
}

#[derive(Clone, PartialEq)]
pub struct UiState {
    pub modal: Option<ModalKind>,
    pub modal_input: String,
    pub modal_error: Option<String>,
    pub modal_busy: bool,
    pub batch: Option<BatchState>,
    pub transfer: Option<FsShelfTransferResponse>,
    pub transfer_busy: bool,
    pub shelf_dest: String,
    pub shelf_zip_name: String,
    pub shelf_convert_format: String,
    pub shelf_convert_results: Vec<FsShelfConvertItem>,
    pub shelf_busy: bool,
    pub resizing: Option<ResizeState>,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            modal: None,
            modal_input: String::new(),
            modal_error: None,
            modal_busy: false,
            batch: None,
            transfer: None,
            transfer_busy: false,
            shelf_dest: String::new(),
            shelf_zip_name: String::new(),
            shelf_convert_format: String::new(),
            shelf_convert_results: Vec::new(),
            shelf_busy: false,
            resizing: None,
        }
    }
}

/// Updates the width of the column currently being dragged.
pub fn update_resize(mut state: Signal<ExplorerState>, ui: Signal<UiState>, client_x: f64) {
    let Some(r) = ui.peek().resizing.clone() else {
        return;
    };
    let w = (r.start_w + (client_x - r.start_x)).clamp(MIN_COL_WIDTH, MAX_COL_WIDTH);
    let mut st = state.write();
    if let Some(p) = st.find_pane_mut(r.pane_id) {
        if r.col < 4 {
            p.col_widths[r.col] = w;
        }
    }
}

/// Ends a column resize drag and persists the new widths for that folder.
pub fn finish_resize(state: Signal<ExplorerState>, mut ui: Signal<UiState>) {
    let Some(r) = ui.peek().resizing.clone() else {
        return;
    };
    {
        let st = state.read();
        if let Some(p) = pane_by_id(&st, r.pane_id) {
            p.persist();
        }
    }
    ui.write().resizing = None;
}

// ---------------------------------------------------------------------------
// Formatting / path helpers
// ---------------------------------------------------------------------------

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn format_modified(ms: u64) -> String {
    if ms == 0 {
        return "—".to_string();
    }
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m) = (rem / 3600, (rem % 3600) / 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if mo <= 2 { y + 1 } else { y };
    format!("{year:04}-{mo:02}-{d:02} {h:02}:{m:02}")
}

pub fn year_month_from_ms(ms: u64) -> (i32, u32) {
    if ms == 0 {
        return (0, 0);
    }
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if mo <= 2 { y + 1 } else { y };
    (year as i32, mo as u32)
}

pub fn month_label(year: i32, month: u32) -> String {
    if year == 0 || month == 0 {
        return "Unknown date".to_string();
    }
    const NAMES: [&str; 12] = [
        "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December",
    ];
    let name = NAMES.get((month as usize).saturating_sub(1)).copied().unwrap_or("Month");
    format!("{name} {year}")
}

/// Short scrubber label: "Dec '26".
pub fn month_short_label(year: i32, month: u32) -> String {
    if year == 0 || month == 0 {
        return "?".to_string();
    }
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = NAMES.get((month as usize).saturating_sub(1)).copied().unwrap_or("?");
    format!("{name} '{}", (year % 100).abs())
}

pub fn kind_icon(kind: &str, is_dir: bool) -> IconKind {
    if is_dir {
        return IconKind::Folder;
    }
    match kind {
        "image" => IconKind::Image,
        "video" => IconKind::Media,
        "audio" => IconKind::Music,
        "archive" => IconKind::Archive,
        "text" => IconKind::Edit,
        _ => IconKind::File,
    }
}

pub fn type_label(entry: &FsEntry) -> String {
    if entry.is_dir {
        "Folder".to_string()
    } else if !entry.ext.is_empty() {
        format!("{} file", entry.ext.to_uppercase())
    } else {
        match entry.kind.as_str() {
            "pdf" => "PDF file".to_string(),
            "text" => "Text file".to_string(),
            "image" => "Image".to_string(),
            "video" => "Video".to_string(),
            "audio" => "Audio".to_string(),
            "archive" => "Archive".to_string(),
            _ => "File".to_string(),
        }
    }
}

fn group_label_for(entry: &FsEntry, group_by: GroupBy) -> String {
    match group_by {
        GroupBy::None => String::new(),
        GroupBy::Type => {
            if entry.is_dir {
                "Folders".to_string()
            } else {
                match entry.kind.as_str() {
                    "image" => "Images".to_string(),
                    "video" => "Videos".to_string(),
                    "audio" => "Audio".to_string(),
                    "archive" => "Archives".to_string(),
                    "pdf" => "PDF documents".to_string(),
                    "text" => "Text files".to_string(),
                    _ => "Other files".to_string(),
                }
            }
        }
        GroupBy::Modified => {
            if entry.modified_ms == 0 {
                "Unknown date".to_string()
            } else {
                let s = format_modified(entry.modified_ms);
                s.chars().take(10).collect()
            }
        }
    }
}

/// True when the filename has an archive suffix browsable in place (Phase C, Module 8).
pub fn is_archive_filename(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    [
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz", ".zip", ".tar", ".7z",
        ".rar",
    ]
    .iter()
    .any(|suffix| low.ends_with(suffix))
}

/// Parent folder for a regular file path (used when opening a search result).
pub fn parent_folder_of_file(path: &str) -> Option<String> {
    if path.contains("::") {
        return parent_path(path);
    }
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let trimmed = path.trim_end_matches(['\\', '/']);
    let idx = trimmed.rfind(sep)?;
    let parent = &trimmed[..idx];
    if parent.is_empty() {
        None
    } else if parent == "/" {
        Some("/".to_string())
    } else if parent.len() == 2 && parent.as_bytes()[1] == b':' {
        Some(format!("{parent}{sep}"))
    } else {
        Some(parent.to_string())
    }
}

/// Splits an absolute path into clickable `(label, absolute_path)` breadcrumb segments.
pub fn path_breadcrumbs(path: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if path.is_empty() {
        return out;
    }
    // Virtual NAS paths (`nas://<provider>/<remote posix path>`): provider root, then segments.
    if path.to_ascii_lowercase().starts_with("nas://") {
        let rest = &path[6..];
        let (provider, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let root_target = format!("nas://{provider}/");
        out.push((format!("NAS: {provider}"), root_target.clone()));
        let mut acc = root_target;
        for seg in tail.split('/').filter(|s| !s.is_empty() && *s != ".") {
            if acc.ends_with('/') {
                acc.push_str(seg);
            } else {
                acc.push('/');
                acc.push_str(seg);
            }
            out.push((seg.to_string(), acc.clone()));
        }
        return out;
    }
    // Virtual archive paths (`<archive path>::<inner posix path>`) show the containing folder,
    // the archive itself (targeting the archive root) and then each inner segment.
    if !path.to_ascii_lowercase().starts_with("nas://") {
        if let Some((archive_path, inner)) = path.split_once("::") {
            if !archive_path.is_empty() && !inner.contains("::") {
                let mut crumbs = path_breadcrumbs(archive_path);
                let root_target = format!("{archive_path}::");
                if let Some(last) = crumbs.last_mut() {
                    last.1 = root_target.clone();
                } else {
                    crumbs.push((archive_path.to_string(), root_target.clone()));
                }
                let mut acc = root_target;
                for seg in inner.split('/').filter(|s| !s.is_empty() && *s != ".") {
                    if acc.ends_with("::") {
                        acc.push_str(seg);
                    } else {
                        acc.push('/');
                        acc.push_str(seg);
                    }
                    crumbs.push((seg.to_string(), acc.clone()));
                }
                return crumbs;
            }
        }
    }
    if let Some((label, root_target, rest)) = android_breadcrumb_prefix(path) {
        out.push((label, root_target.clone()));
        let mut acc = root_target;
        for (i, seg) in rest.split('/').filter(|s| !s.is_empty() && *s != ".").enumerate() {
            if acc.ends_with('/') {
                acc.push_str(seg);
            } else {
                acc.push('/');
                acc.push_str(seg);
            }
            let seg_label = if i == 0 {
                friendly_segment_label(seg).to_string()
            } else {
                seg.to_string()
            };
            out.push((seg_label, acc.clone()));
        }
        return out;
    }
    if path.starts_with("\\\\") {
        let parts: Vec<&str> = path
            .trim_start_matches('\\')
            .split('\\')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() >= 2 {
            let root = format!("\\\\{}\\{}", parts[0], parts[1]);
            out.push((root.clone(), root.clone()));
            let mut acc = root;
            for seg in parts.iter().skip(2) {
                acc = format!("{acc}\\{seg}");
                out.push((seg.to_string(), acc.clone()));
            }
        }
        return out;
    }
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let bytes = path.as_bytes();
    let rest: &str;
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let root = format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
        out.push((root.clone(), root));
        rest = &path[2..];
    } else if let Some(stripped) = path.strip_prefix('/') {
        out.push(("/".to_string(), "/".to_string()));
        rest = stripped;
    } else {
        rest = path;
    }
    let mut acc = out.last().map(|(_, p)| p.clone()).unwrap_or_default();
    for seg in rest.split(sep).filter(|s| !s.is_empty() && *s != ".") {
        if acc.ends_with(sep) || acc.is_empty() {
            acc = format!("{acc}{seg}");
        } else {
            acc = format!("{acc}{sep}{seg}");
        }
        out.push((seg.to_string(), acc.clone()));
    }
    out
}

pub fn parent_path(path: &str) -> Option<String> {
    let crumbs = path_breadcrumbs(path);
    if crumbs.len() > 1 {
        crumbs.get(crumbs.len() - 2).map(|(_, p)| p.clone())
    } else {
        None
    }
}

/// Splits a path into its root prefix (`C:\`, `/`, `\\server\share\` or empty) and segments.
fn split_path(path: &str) -> (String, Vec<String>) {
    let sep = if path.contains('\\') { '\\' } else { '/' };
    if path.to_ascii_lowercase().starts_with("nas://") {
        let rest = &path[6..];
        let (provider, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let root = format!("nas://{provider}/");
        let segs = tail
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .map(|s| s.to_string())
            .collect();
        return (root, segs);
    }
    if let Some(rest) = path.strip_prefix("\\\\") {
        let parts: Vec<&str> = rest.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
        if parts.len() >= 2 {
            let root = format!("\\\\{}\\{}\\", parts[0], parts[1]);
            let segs = parts[2..].iter().map(|s| s.to_string()).collect();
            return (root, segs);
        }
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let root = format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
        let rest = &path[2..];
        let segs = rest
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        return (root, segs);
    }
    if path.starts_with('/') {
        let segs = path
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        return ("/".to_string(), segs);
    }
    let _ = sep;
    let segs = path
        .split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    (String::new(), segs)
}

fn join_path(root: &str, segs: &[String], sep: char) -> String {
    let mut out = root.to_string();
    if !out.is_empty() && !out.ends_with(sep) && !out.ends_with(['\\', '/']) {
        out.push(sep);
    }
    let joined = segs.join(&sep.to_string());
    out.push_str(&joined);
    if out.is_empty() {
        sep.to_string()
    } else {
        out
    }
}

/// Computes the matching relative path for the other pane when sync navigation is enabled.
pub fn sync_target(old: &str, new: &str, other_old: &str) -> String {
    let sep = if old.contains('\\') { '\\' } else { '/' };
    let (_, old_segs) = split_path(old);
    let (_, new_segs) = split_path(new);
    let common = old_segs
        .iter()
        .zip(new_segs.iter())
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .count();
    if common == old_segs.len() && new_segs.len() > old_segs.len() {
        let (root, mut osegs) = split_path(other_old);
        for s in &new_segs[common..] {
            osegs.push(s.clone());
        }
        join_path(&root, &osegs, sep)
    } else if common == new_segs.len() && old_segs.len() > new_segs.len() {
        let drop_n = old_segs.len() - new_segs.len();
        let (root, osegs) = split_path(other_old);
        let keep = osegs.len().saturating_sub(drop_n);
        join_path(&root, &osegs[..keep], sep)
    } else {
        new.to_string()
    }
}

// ---------------------------------------------------------------------------
// Folder comparison
// ---------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq)]
pub struct CompareResult {
    pub active: bool,
    pub only_left: usize,
    pub only_right: usize,
    pub newer: usize,
    pub size_differs: usize,
    pub left_marks: HashMap<String, &'static str>,
    pub right_marks: HashMap<String, &'static str>,
}

pub fn compute_compare(left: &Pane, right: Option<&Pane>, mode: CompareMode) -> CompareResult {
    let Some(right) = right else {
        return CompareResult::default();
    };
    let mut res = CompareResult {
        active: true,
        ..Default::default()
    };
    let rmap: HashMap<String, &FsEntry> = right
        .entries
        .iter()
        .map(|e| (e.name.to_lowercase(), e))
        .collect();
    let lmap: HashMap<String, &FsEntry> = left
        .entries
        .iter()
        .map(|e| (e.name.to_lowercase(), e))
        .collect();
    for e in &left.entries {
        let key = e.name.to_lowercase();
        match rmap.get(&key) {
            None => {
                res.only_left += 1;
                if mode == CompareMode::OnlyLeft {
                    res.left_marks.insert(e.path.clone(), "cmp-only-left");
                }
            }
            Some(r) => {
                let l_newer = e.modified_ms > r.modified_ms;
                let r_newer = r.modified_ms > e.modified_ms;
                if l_newer || r_newer {
                    res.newer += 1;
                }
                if l_newer && mode == CompareMode::Newer {
                    res.left_marks.insert(e.path.clone(), "cmp-newer");
                }
                if !e.is_dir && !r.is_dir && e.size != r.size {
                    res.size_differs += 1;
                    if mode == CompareMode::SizeDiffers {
                        res.left_marks.insert(e.path.clone(), "cmp-size");
                        res.right_marks.insert(r.path.clone(), "cmp-size");
                    }
                }
            }
        }
    }
    for r in &right.entries {
        let key = r.name.to_lowercase();
        match lmap.get(&key) {
            None => {
                res.only_right += 1;
                if mode == CompareMode::OnlyRight {
                    res.right_marks.insert(r.path.clone(), "cmp-only-right");
                }
            }
            Some(l) => {
                if r.modified_ms > l.modified_ms && mode == CompareMode::Newer {
                    res.right_marks.insert(r.path.clone(), "cmp-newer");
                }
            }
        }
    }
    res
}

// ---------------------------------------------------------------------------
// Focus helpers
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
pub fn focus_element_by_id(id: &str) {
    use wasm_bindgen::JsCast;
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(id))
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn focus_element_by_id(_id: &str) {}

pub fn focus_explorer() {
    focus_element_by_id("fs-explorer-root");
}

/// Scrolls a pane's content back to the top after navigating to a different folder.
pub fn reset_pane_scroll(pane_id: u64) {
    let js = format!(
        "(() => {{ const el = document.getElementById('fs-content-{pane_id}'); if (el) el.scrollTop = 0; }})()"
    );
    spawn(async move {
        let _ = document::eval(&js).await;
    });
}

pub fn focus_address_input(pane_id: u64) {
    let id = format!("fs-address-input-{pane_id}");
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        if let Some(input) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(&id))
            .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
        {
            let _ = input.focus();
            input.select();
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = id;
    }
}

// ---------------------------------------------------------------------------
// Pane operations (loading, navigation, selection, sorting)
// ---------------------------------------------------------------------------

pub fn update_pane_by_id<F: FnOnce(&mut Pane)>(mut state: Signal<ExplorerState>, pane_id: u64, f: F) {
    let mut st = state.write();
    if let Some(pane) = st.find_pane_mut(pane_id) {
        f(pane);
    }
}

/// Loads (or reloads/appends) a pane's directory listing from the backend.
pub fn load_pane(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
    append: bool,
) {
    let (path, sort_by, sort_order, show_hidden, cursor, seq, pane_id) = {
        let mut st = state.write();
        let Some(tab) = st.tabs.get_mut(tab_idx) else {
            return;
        };
        let Some(pane) = tab.panes.get_mut(pane_idx) else {
            return;
        };
        pane.list_seq += 1;
        let seq = pane.list_seq;
        if append {
            let Some(cur) = pane.next_cursor.clone() else {
                return;
            };
            pane.loading_more = true;
            (
                pane.path.clone(),
                pane.sort_by.clone(),
                pane.sort_order.clone(),
                pane.show_hidden,
                Some(cur),
                seq,
                pane.id,
            )
        } else {
            pane.loading = true;
            pane.load_error = None;
            pane.loading_more = false;
            pane.address_input = pane.path.clone();
            (
                pane.path.clone(),
                pane.sort_by.clone(),
                pane.sort_order.clone(),
                pane.show_hidden,
                None,
                seq,
                pane.id,
            )
        }
    };
    if path.trim().is_empty() {
        update_pane_by_id(state, pane_id, |p| p.loading = false);
        return;
    }
    let api_miller = api.clone();
    let api_sizes = api.clone();
    spawn(async move {
        let result = api
            .fs_list(
                &path,
                &sort_by,
                &sort_order,
                show_hidden,
                cursor.as_deref(),
                PAGE_LIMIT,
            )
            .await;
        let journal_res = if append {
            None
        } else {
            Some(api.fs_journal().await)
        };
        let mut load_miller = false;
        let mut size_dirs: Vec<String> = Vec::new();
        let mut size_gen: u64 = 0;
        {
            let mut st = state.write();
            let Some(pane) = st.find_pane_mut(pane_id) else {
                return;
            };
            if pane.list_seq != seq {
                return;
            }
            match result {
                Ok(res) => {
                    if append {
                        let mut seen: HashSet<String> =
                            pane.entries.iter().map(|e| e.path.clone()).collect();
                        for entry in res.entries {
                            if seen.insert(entry.path.clone()) {
                                pane.entries.push(entry);
                            }
                        }
                        pane.loading_more = false;
                    } else {
                        pane.entries = res.entries;
                        pane.selected.clear();
                        pane.last_anchor = None;
                        pane.scroll_top = 0.0;
                        pane.loading = false;
                        pane.load_error = None;
                        if pane.view_mode == ViewMode::Columns {
                            load_miller = true;
                        }
                        size_dirs = pane
                            .entries
                            .iter()
                            .filter(|e| e.is_dir && !e.path.contains("::"))
                            .take(30)
                            .map(|e| e.path.clone())
                            .collect();
                    }
                    pane.total = res.total;
                    pane.next_cursor = res.next_cursor;
                    if let Some(Ok(j)) = journal_res {
                        st.journal = j;
                    }
                }
                Err(err) => {
                    if append {
                        pane.loading_more = false;
                    } else {
                        pane.entries.clear();
                        pane.total = 0;
                        pane.next_cursor = None;
                        pane.loading = false;
                        pane.load_error = Some(err);
                    }
                }
            }
            if !size_dirs.is_empty() {
                st.folder_sizes_gen = st.folder_sizes_gen.wrapping_add(1);
                size_gen = st.folder_sizes_gen;
                size_dirs.retain(|p| !st.folder_sizes.contains_key(p));
            }
        }
        if load_miller {
            load_miller_columns(state, api_miller, pane_id);
        }
        if !size_dirs.is_empty() {
            spawn_folder_sizes(state, api_sizes, size_dirs, size_gen);
        }
    });
}

fn spawn_folder_sizes(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    dirs: Vec<String>,
    gen: u64,
) {
    spawn(async move {
        for dir in dirs {
            if state.read().folder_sizes_gen != gen {
                return;
            }
            if let Ok(stat) = api.fs_stat(&dir, true).await {
                if state.read().folder_sizes_gen != gen {
                    return;
                }
                if stat.recursive_size {
                    let mut st = state.write();
                    if st.folder_sizes.len() >= 500 {
                        st.folder_sizes.clear();
                    }
                    st.folder_sizes.insert(dir, stat.entry.size);
                }
            }
        }
    });
}

fn entry_size_label(
    entry: &FsEntry,
    folder_sizes: &HashMap<String, u64>,
    empty_dir: &str,
) -> String {
    if entry.is_dir {
        folder_sizes
            .get(&entry.path)
            .map(|&b| format_bytes(b))
            .unwrap_or_else(|| empty_dir.to_string())
    } else {
        format_bytes(entry.size)
    }
}

// ---------------------------------------------------------------------------
// Miller (Columns) view
// ---------------------------------------------------------------------------

pub fn path_display_name(path: &str) -> String {
    path_breadcrumbs(path)
        .last()
        .map(|(label, _)| label.clone())
        .unwrap_or_else(|| path.to_string())
}

/// Ancestor folders shown as leading Miller columns (closest to the current folder, capped).
pub fn miller_ancestor_paths(path: &str) -> Vec<String> {
    let crumbs = path_breadcrumbs(path);
    if crumbs.len() <= 1 {
        return Vec::new();
    }
    let mut out: Vec<String> = crumbs[..crumbs.len() - 1]
        .iter()
        .map(|(_, p)| p.clone())
        .collect();
    if out.len() > MILLER_MAX_ANCESTORS {
        out = out.split_off(out.len() - MILLER_MAX_ANCESTORS);
    }
    out
}

/// Loads ancestor listings and the selected-folder preview for a pane in Columns view.
pub fn load_miller_columns(mut state: Signal<ExplorerState>, api: ApiClient, pane_id: u64) {
    let (path, show_hidden, ancestors, preview_dir, seq, preview_seq) = {
        let mut st = state.write();
        let Some(pane) = st.find_pane_mut(pane_id) else {
            return;
        };
        if pane.view_mode != ViewMode::Columns {
            return;
        }
        pane.miller_seq += 1;
        pane.miller_preview_seq += 1;
        let seq = pane.miller_seq;
        let preview_seq = pane.miller_preview_seq;
        let path = pane.path.clone();
        let show_hidden = pane.show_hidden;
        let ancestors = miller_ancestor_paths(&path);
        let preview_dir = if pane.selected.len() == 1 {
            let selected = pane.selected.iter().next().cloned().unwrap_or_default();
            pane.entries
                .iter()
                .find(|e| e.path == selected && e.is_dir)
                .map(|e| e.path.clone())
        } else {
            None
        };
        pane.miller_parents = ancestors
            .iter()
            .map(|p| MillerColumn {
                path: p.clone(),
                entries: Vec::new(),
                loading: true,
                error: None,
            })
            .collect();
        pane.miller_preview = preview_dir.as_ref().map(|p| MillerColumn {
            path: p.clone(),
            entries: Vec::new(),
            loading: true,
            error: None,
        });
        pane.miller_scroll = 0.0;
        (path, show_hidden, ancestors, preview_dir, seq, preview_seq)
    };
    if path.trim().is_empty() {
        return;
    }
    spawn(async move {
        let mut parent_cols: Vec<MillerColumn> = Vec::with_capacity(ancestors.len());
        for ancestor in ancestors {
            let col = match api
                .fs_list(&ancestor, "name", "asc", show_hidden, None, PAGE_LIMIT)
                .await
            {
                Ok(res) => MillerColumn {
                    path: ancestor,
                    entries: res.entries,
                    loading: false,
                    error: None,
                },
                Err(err) => MillerColumn {
                    path: ancestor,
                    entries: Vec::new(),
                    loading: false,
                    error: Some(err),
                },
            };
            parent_cols.push(col);
        }
        let preview_col = match preview_dir {
            Some(dir) => Some(
                match api
                    .fs_list(&dir, "name", "asc", show_hidden, None, PAGE_LIMIT)
                    .await
                {
                    Ok(res) => MillerColumn {
                        path: dir,
                        entries: res.entries,
                        loading: false,
                        error: None,
                    },
                    Err(err) => MillerColumn {
                        path: dir,
                        entries: Vec::new(),
                        loading: false,
                        error: Some(err),
                    },
                },
            ),
            None => None,
        };
        let mut st = state.write();
        let Some(pane) = st.find_pane_mut(pane_id) else {
            return;
        };
        if pane.miller_seq != seq {
            return;
        }
        pane.miller_parents = parent_cols;
        if pane.miller_preview_seq == preview_seq {
            pane.miller_preview = preview_col;
        }
    });
}

/// Refreshes only the preview column after selection changes inside Columns view.
pub fn refresh_miller_preview(mut state: Signal<ExplorerState>, api: ApiClient, pane_id: u64) {
    let (show_hidden, preview_dir, preview_seq) = {
        let mut st = state.write();
        let Some(pane) = st.find_pane_mut(pane_id) else {
            return;
        };
        if pane.view_mode != ViewMode::Columns || pane.loading {
            return;
        }
        pane.miller_preview_seq += 1;
        let preview_seq = pane.miller_preview_seq;
        let show_hidden = pane.show_hidden;
        let preview_dir = if pane.selected.len() == 1 {
            let selected = pane.selected.iter().next().cloned().unwrap_or_default();
            pane.entries
                .iter()
                .find(|e| e.path == selected && e.is_dir)
                .map(|e| e.path.clone())
        } else {
            None
        };
        pane.miller_preview = preview_dir.as_ref().map(|p| MillerColumn {
            path: p.clone(),
            entries: Vec::new(),
            loading: true,
            error: None,
        });
        (show_hidden, preview_dir, preview_seq)
    };
    let Some(dir) = preview_dir else {
        return;
    };
    spawn(async move {
        let col = match api
            .fs_list(&dir, "name", "asc", show_hidden, None, PAGE_LIMIT)
            .await
        {
            Ok(res) => MillerColumn {
                path: dir,
                entries: res.entries,
                loading: false,
                error: None,
            },
            Err(err) => MillerColumn {
                path: dir,
                entries: Vec::new(),
                loading: false,
                error: Some(err),
            },
        };
        let mut st = state.write();
        let Some(pane) = st.find_pane_mut(pane_id) else {
            return;
        };
        if pane.miller_preview_seq != preview_seq {
            return;
        }
        let still_selected = pane.selected.len() == 1
            && pane.selected.iter().next().map(|p| p == &col.path).unwrap_or(false);
        if still_selected {
            pane.miller_preview = Some(col);
        }
    });
}

pub fn refresh_pane(
    state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
) {
    load_pane(state, api, tab_idx, pane_idx, false);
}

/// Reloads every loaded pane across all tabs (after background jobs finish or undo/redo).
pub fn refresh_all_panes(state: Signal<ExplorerState>, api: ApiClient) {
    let targets: Vec<(usize, usize)> = {
        let st = state.read();
        let mut out = Vec::new();
        for (ti, tab) in st.tabs.iter().enumerate() {
            for (pi, pane) in tab.panes.iter().enumerate() {
                if !pane.path.trim().is_empty() {
                    out.push((ti, pi));
                }
            }
        }
        out
    };
    for (ti, pi) in targets {
        load_pane(state, api.clone(), ti, pi, false);
    }
}

pub fn navigate_pane(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
    path: String,
    sync: bool,
) {
    let target = path.trim().to_string();
    if target.is_empty() {
        return;
    }
    let (other_target, moved_pane_id): (Option<(usize, String)>, u64) = {
        let mut st = state.write();
        let Some(tab) = st.tabs.get_mut(tab_idx) else {
            return;
        };
        if pane_idx >= tab.panes.len() {
            return;
        }
        let moved_pane_id = tab.panes[pane_idx].id;
        let old_path = tab.panes[pane_idx].path.clone();
        if old_path == target {
            drop(st);
            load_pane(state, api, tab_idx, pane_idx, false);
            return;
        }
        {
            let pane = &mut tab.panes[pane_idx];
            let idx = pane.history_idx;
            if idx + 1 < pane.history.len() {
                pane.history.truncate(idx + 1);
            }
            if !pane.history.last().map(|p| p == &target).unwrap_or(false) {
                pane.history.push(target.clone());
            }
            pane.history_idx = pane.history.len().saturating_sub(1);
        }
        let other = if sync
            && tab.split
            && tab.sync_nav
            && tab.panes.len() == 2
            && !target.contains("::")
        {
            let other_idx = if pane_idx == 0 { 1 } else { 0 };
            let other_old = tab.panes[other_idx].path.clone();
            let candidate = sync_target(&old_path, &target, &other_old);
            if candidate != other_old && !candidate.trim().is_empty() {
                Some((other_idx, candidate))
            } else {
                None
            }
        } else {
            None
        };
        let target_has_prefs = has_folder_prefs(&target);
        {
            let pane = &mut tab.panes[pane_idx];
            pane.path = target.clone();
            pane.address_input = target.clone();
            pane.selected.clear();
            pane.last_anchor = None;
            pane.scroll_top = 0.0;
            pane.next_cursor = None;
            pane.load_error = None;
            if target_has_prefs {
                pane.apply_prefs();
            } else {
                // Folders without saved preferences inherit the current view settings
                // (keeps Miller columns / List / Icons while diving) and remember them.
                pane.persist();
            }
        }
        st.quick_look = None;
        (other, moved_pane_id)
    };
    load_pane(state, api.clone(), tab_idx, pane_idx, false);
    reset_pane_scroll(moved_pane_id);
    if let Some((other_idx, other_path)) = other_target {
        // Update the synced pane's history and path without recursing back into sync.
        navigate_pane(state, api, tab_idx, other_idx, other_path, false);
    }
}

pub fn go_history_pane(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
    delta: i64,
) {
    let (target, moved_pane_id) = {
        let mut st = state.write();
        let Some(tab) = st.tabs.get_mut(tab_idx) else {
            return;
        };
        let Some(pane) = tab.panes.get_mut(pane_idx) else {
            return;
        };
        let next = pane.history_idx as i64 + delta;
        if next < 0 || next as usize >= pane.history.len() {
            return;
        }
        let moved_pane_id = pane.id;
        pane.history_idx = next as usize;
        let path = pane.history[next as usize].clone();
        let path_has_prefs = has_folder_prefs(&path);
        pane.path = path.clone();
        pane.address_input = path.clone();
        pane.selected.clear();
        pane.last_anchor = None;
        pane.scroll_top = 0.0;
        pane.next_cursor = None;
        pane.load_error = None;
        if path_has_prefs {
            pane.apply_prefs();
        } else {
            pane.persist();
        }
        st.quick_look = None;
        (path, moved_pane_id)
    };
    load_pane(state, api, tab_idx, pane_idx, false);
    reset_pane_scroll(moved_pane_id);
    let _ = target;
}

pub fn go_up_pane(state: Signal<ExplorerState>, api: ApiClient, tab_idx: usize, pane_idx: usize) {
    let path = {
        let st = state.read();
        st.tabs
            .get(tab_idx)
            .and_then(|t| t.panes.get(pane_idx))
            .map(|p| p.path.clone())
            .unwrap_or_default()
    };
    if let Some(parent) = parent_path(&path) {
        navigate_pane(state, api, tab_idx, pane_idx, parent, true);
    }
}

pub fn entry_click_pane(
    mut state: Signal<ExplorerState>,
    tab_idx: usize,
    pane_idx: usize,
    idx: usize,
    ctrl: bool,
    shift: bool,
) {
    focus_explorer();
    let mut st = state.write();
    let Some(tab) = st.tabs.get_mut(tab_idx) else {
        return;
    };
    let Some(pane) = tab.panes.get_mut(pane_idx) else {
        return;
    };
    let paths: Vec<String> = pane.entries.iter().map(|e| e.path.clone()).collect();
    if idx >= paths.len() {
        return;
    }
    if shift {
        if let Some(anchor) = pane.last_anchor {
            let lo = anchor.min(idx);
            let hi = anchor.max(idx).min(paths.len() - 1);
            pane.selected.clear();
            for p in &paths[lo..=hi] {
                pane.selected.insert(p.clone());
            }
        } else {
            pane.selected.clear();
            pane.selected.insert(paths[idx].clone());
            pane.last_anchor = Some(idx);
        }
    } else if ctrl {
        let p = paths[idx].clone();
        if !pane.selected.remove(&p) {
            pane.selected.insert(p);
        }
        pane.last_anchor = Some(idx);
    } else {
        pane.selected.clear();
        pane.selected.insert(paths[idx].clone());
        pane.last_anchor = Some(idx);
    }
}

pub fn entry_open_pane(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
    idx: usize,
) {
    let entry = {
        let st = state.read();
        st.tabs
            .get(tab_idx)
            .and_then(|t| t.panes.get(pane_idx))
            .and_then(|p| p.entries.get(idx))
            .cloned()
    };
    if let Some(entry) = entry {
        if entry.is_dir {
            navigate_pane(state, api, tab_idx, pane_idx, entry.path, true);
        } else if !entry.path.contains("::") && is_archive_filename(&entry.name) {
            // Double-clicking an archive browses inside it like a normal folder.
            let target = format!("{}::", entry.path);
            navigate_pane(state, api, tab_idx, pane_idx, target, true);
        } else {
            state.write().quick_look = Some(entry);
        }
    }
}

pub fn select_all_pane(mut state: Signal<ExplorerState>, tab_idx: usize, pane_idx: usize) {
    let mut st = state.write();
    if let Some(tab) = st.tabs.get_mut(tab_idx) {
        if let Some(pane) = tab.panes.get_mut(pane_idx) {
            let paths: Vec<String> = pane.entries.iter().map(|e| e.path.clone()).collect();
            pane.selected.clear();
            pane.selected.extend(paths);
        }
    }
}

pub fn set_pane_view(
    mut state: Signal<ExplorerState>,
    tab_idx: usize,
    pane_idx: usize,
    mode: ViewMode,
) {
    let mut st = state.write();
    if let Some(tab) = st.tabs.get_mut(tab_idx) {
        if let Some(pane) = tab.panes.get_mut(pane_idx) {
            pane.view_mode = mode;
            pane.persist();
        }
    }
}

pub fn set_pane_group(
    mut state: Signal<ExplorerState>,
    tab_idx: usize,
    pane_idx: usize,
    group: GroupBy,
) {
    let mut st = state.write();
    if let Some(tab) = st.tabs.get_mut(tab_idx) {
        if let Some(pane) = tab.panes.get_mut(pane_idx) {
            pane.group_by = group;
            pane.persist();
        }
    }
}

pub fn set_pane_sort(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
    col: &str,
) {
    let mut changed = false;
    {
        let mut st = state.write();
        if let Some(tab) = st.tabs.get_mut(tab_idx) {
            if let Some(pane) = tab.panes.get_mut(pane_idx) {
                if pane.sort_by == col {
                    pane.sort_order = if pane.sort_order == "asc" {
                        "desc".to_string()
                    } else {
                        "asc".to_string()
                    };
                } else {
                    pane.sort_by = col.to_string();
                    pane.sort_order = "asc".to_string();
                }
                pane.persist();
                changed = true;
            }
        }
    }
    if changed {
        load_pane(state, api, tab_idx, pane_idx, false);
    }
}

pub fn toggle_pane_hidden(
    mut state: Signal<ExplorerState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
) {
    let mut changed = false;
    {
        let mut st = state.write();
        if let Some(tab) = st.tabs.get_mut(tab_idx) {
            if let Some(pane) = tab.panes.get_mut(pane_idx) {
                pane.show_hidden = !pane.show_hidden;
                pane.persist();
                changed = true;
            }
        }
    }
    if changed {
        load_pane(state, api, tab_idx, pane_idx, false);
    }
}

// ---------------------------------------------------------------------------
// Tab operations
// ---------------------------------------------------------------------------

pub fn new_tab(mut state: Signal<ExplorerState>, api: ApiClient, path: Option<String>) {
    let start_path = path
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| {
            let st = state.read();
            st.active_pane()
                .map(|p| p.path.clone())
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| st.home_path.clone())
        });
    let tab_idx = {
        let mut st = state.write();
        let tab_id = st.alloc_id();
        let pane_id = st.alloc_id();
        let pane = Pane::new(pane_id, &start_path);
        let tab = Tab {
            id: tab_id,
            pinned: false,
            panes: vec![pane],
            active_pane: 0,
            split: false,
            sync_nav: false,
            compare_mode: CompareMode::Off,
        };
        st.tabs.push(tab);
        st.active_tab = st.tabs.len() - 1;
        st.active_tab
    };
    if !start_path.trim().is_empty() {
        load_pane(state, api, tab_idx, 0, false);
    }
}

pub fn close_tab(mut state: Signal<ExplorerState>, api: ApiClient, idx: usize) {
    let need_new = {
        let mut st = state.write();
        if idx >= st.tabs.len() {
            return;
        }
        st.tabs.remove(idx);
        if st.tabs.is_empty() {
            true
        } else {
            if st.active_tab >= st.tabs.len() {
                st.active_tab = st.tabs.len() - 1;
            } else if idx < st.active_tab {
                st.active_tab -= 1;
            }
            false
        }
    };
    if need_new {
        let home = {
            let st = state.read();
            st.home_path.clone()
        };
        new_tab(state, api, Some(home));
    }
}

pub fn activate_tab(mut state: Signal<ExplorerState>, idx: usize) {
    let mut st = state.write();
    if idx < st.tabs.len() {
        st.active_tab = idx;
        st.quick_look = None;
    }
}

pub fn toggle_tab_pin(mut state: Signal<ExplorerState>, idx: usize) {
    let mut st = state.write();
    if let Some(tab) = st.tabs.get_mut(idx) {
        tab.pinned = !tab.pinned;
    }
}

pub fn toggle_split(mut state: Signal<ExplorerState>, api: ApiClient) {
    let (to_load, to_clear) = {
        let mut st = state.write();
        let active_tab_idx = st.active_tab;
        if active_tab_idx >= st.tabs.len() {
            return;
        }
        let is_split = {
            let tab = &st.tabs[active_tab_idx];
            tab.split && tab.panes.len() == 2
        };
        if is_split {
            let tab = &mut st.tabs[active_tab_idx];
            tab.panes.truncate(1);
            tab.split = false;
            tab.active_pane = 0;
            tab.compare_mode = CompareMode::Off;
            (None, true)
        } else {
            let base_path = st.tabs[active_tab_idx]
                .panes
                .first()
                .map(|p| p.path.clone())
                .unwrap_or_default();
            let pane_id = st.next_id;
            st.next_id += 1;
            let pane = Pane::new(pane_id, &base_path);
            let tab = &mut st.tabs[active_tab_idx];
            tab.panes.push(pane);
            tab.split = true;
            tab.compare_mode = CompareMode::OnlyLeft;
            tab.active_pane = 1;
            (Some((active_tab_idx, base_path)), false)
        }
    };
    if to_clear {
        state.write().quick_look = None;
    }
    if let Some((tab_idx, path)) = to_load {
        if !path.trim().is_empty() {
            load_pane(state, api, tab_idx, 1, false);
        }
    }
}

// ---------------------------------------------------------------------------
// Pane renderer
// ---------------------------------------------------------------------------

pub fn pane_by_id(st: &ExplorerState, pane_id: u64) -> Option<&Pane> {
    for tab in st.tabs.iter() {
        for pane in tab.panes.iter() {
            if pane.id == pane_id {
                return Some(pane);
            }
        }
    }
    None
}

fn render_miller_column(
    mut state: Signal<ExplorerState>,
    col: &MillerColumn,
    in_path_child: Option<&str>,
    navigate: Callback<String>,
) -> Element {
    let col_path = col.path.clone();
    let col_title = path_display_name(&col_path);
    let highlight = in_path_child.unwrap_or_default().to_string();
    rsx! {
        div { class: "fs-miller-col ancestor",
            div { class: "fs-miller-col-head", title: "{friendly_storage_path(&col_path)}", span { "{col_title}" } }
            div { class: "fs-miller-col-body",
                if col.loading {
                    div { class: "fs-miller-empty", "Loading…" }
                } else if let Some(err) = col.error.clone() {
                    div { class: "fs-miller-empty", title: "{err}", "Unavailable" }
                } else if col.entries.is_empty() {
                    div { class: "fs-miller-empty", "Empty" }
                } else {
                    for entry in col.entries.iter() {
                        {
                            let entry = entry.clone();
                            let is_dir = entry.is_dir;
                            let epath = entry.path.clone();
                            let target = entry.path.clone();
                            let ql_entry = entry.clone();
                            let row_cls = if entry.path == highlight {
                                "fs-miller-row in-path"
                            } else {
                                "fs-miller-row"
                            };
                            let nav = navigate.clone();
                            rsx! {
                                div {
                                    key: "{epath}",
                                    class: "{row_cls}",
                                    title: "{friendly_storage_path(&entry.path)}",
                                    onclick: move |_| {
                                        if is_dir {
                                            nav.call(target.clone());
                                        }
                                    },
                                    ondoubleclick: move |_| {
                                        if !is_dir {
                                            state.write().quick_look = Some(ql_entry.clone());
                                        }
                                    },
                                    Icon { kind: kind_icon(&entry.kind, is_dir), size: 15 }
                                    span { class: "fs-miller-name", "{entry.name}" }
                                    if is_dir {
                                        Icon { kind: IconKind::ChevronRight, size: 13, class: "fs-miller-chevron".to_string() }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_miller_preview(
    mut state: Signal<ExplorerState>,
    preview_dir: Option<&str>,
    preview_col: Option<&MillerColumn>,
    preview_file: Option<&FsEntry>,
    navigate: Callback<String>,
) -> Element {
    if let Some(dir) = preview_dir {
        let dir_title = path_display_name(dir);
        let mut body: Vec<Element> = Vec::new();
        match preview_col {
            None => {
                body.push(rsx! { div { class: "fs-miller-empty", "Loading…" } });
            }
            Some(col) if col.loading => {
                body.push(rsx! { div { class: "fs-miller-empty", "Loading…" } });
            }
            Some(col) => {
                if let Some(err) = col.error.clone() {
                    body.push(rsx! { div { class: "fs-miller-empty", title: "{err}", "Unavailable" } });
                } else if col.entries.is_empty() {
                    body.push(rsx! { div { class: "fs-miller-empty", "Empty folder" } });
                } else {
                    for entry in col.entries.iter() {
                        let entry = entry.clone();
                        let is_dir = entry.is_dir;
                        let epath = entry.path.clone();
                        let target = entry.path.clone();
                        let ql_entry = entry.clone();
                        let nav = navigate.clone();
                        body.push(rsx! {
                            div {
                                key: "{epath}",
                                class: "fs-miller-row",
                                title: "{friendly_storage_path(&entry.path)}",
                                onclick: move |_| {
                                    if is_dir {
                                        nav.call(target.clone());
                                    }
                                },
                                ondoubleclick: move |_| {
                                    if !is_dir {
                                        state.write().quick_look = Some(ql_entry.clone());
                                    }
                                },
                                Icon { kind: kind_icon(&entry.kind, is_dir), size: 15 }
                                span { class: "fs-miller-name", "{entry.name}" }
                                if is_dir {
                                    Icon { kind: IconKind::ChevronRight, size: 13, class: "fs-miller-chevron".to_string() }
                                }
                            }
                        });
                    }
                }
            }
        }
        return rsx! {
            div { class: "fs-miller-col preview",
                div { class: "fs-miller-col-head", title: "{friendly_storage_path(&dir)}", span { "{dir_title}" } }
                div { class: "fs-miller-col-body",
                    for node in body {
                        {node}
                    }
                }
            }
        };
    }
    if let Some(entry) = preview_file {
        let entry = entry.clone();
        let entry_path_display = friendly_storage_path(&entry.path);
        return rsx! {
            div { class: "fs-miller-col preview",
                div { class: "fs-miller-col-head", title: "{entry_path_display}", span { "Preview" } }
                div { class: "fs-miller-col-body",
                    div { class: "fs-miller-preview-card",
                        div { class: "fs-miller-preview-icon",
                            Icon { kind: kind_icon(&entry.kind, false), size: 40 }
                        }
                        div { class: "fs-miller-preview-name", title: "{entry_path_display}", "{entry.name}" }
                        div { class: "fs-miller-preview-meta", "{type_label(&entry)}" }
                        div { class: "fs-miller-preview-meta", "{format_bytes(entry.size)}" }
                        div { class: "fs-miller-preview-meta", "Modified {format_modified(entry.modified_ms)}" }
                        div { class: "fs-miller-preview-path", title: "{entry_path_display}", "{entry_path_display}" }
                        button {
                            class: "btn-secondary fs-miller-preview-btn",
                            r#type: "button",
                            onclick: move |_| {
                                state.write().quick_look = Some(entry.clone());
                            },
                            Icon { kind: IconKind::Eye, size: 14 }
                            span { "Quick Look (Space)" }
                        }
                    }
                }
            }
        };
    }
    rsx! {
        div { class: "fs-miller-col preview",
            div { class: "fs-miller-col-head", span { "Preview" } }
            div { class: "fs-miller-col-body",
                div { class: "fs-miller-empty", "Select a folder or file to preview." }
            }
        }
    }
}

/// Uncropped photo image with graceful fallback when a thumbnail cannot be decoded.
#[component]
fn FsPhotoImage(url: String, alt: String) -> Element {
    let mut broken = use_signal(|| false);
    if broken() || url.is_empty() {
        rsx! {
            div { class: "fs-photo-fallback",
                Icon { kind: IconKind::Image, size: 32 }
                span { "No preview" }
            }
        }
    } else {
        rsx! {
            img {
                class: "fs-photo-img",
                src: "{url}",
                alt: "{alt}",
                loading: "lazy",
                decoding: "async",
                draggable: "false",
                onerror: move |_| broken.set(true),
            }
        }
    }
}

/// Disk-cached thumbnail with graceful icon fallback when decoding is unavailable.
#[component]
fn FsThumb(
    url: String,
    kind: String,
    is_dir: bool,
    #[props(default = 34)] icon_size: u32,
) -> Element {
    let mut broken = use_signal(|| false);
    let can_thumb = !is_dir && matches!(kind.as_str(), "image" | "video");
    if can_thumb && !broken() && !url.is_empty() {
        rsx! {
            div { class: "fs-icon-glyph fs-icon-thumb",
                img {
                    src: "{url}",
                    alt: "",
                    loading: "lazy",
                    decoding: "async",
                    draggable: "false",
                    onerror: move |_| broken.set(true),
                }
            }
        }
    } else {
        rsx! {
            div { class: "fs-icon-glyph",
                Icon { kind: kind_icon(&kind, is_dir), size: icon_size }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_pane(
    mut state: Signal<ExplorerState>,
    mut ui: Signal<UiState>,
    api: ApiClient,
    tab_idx: usize,
    pane_idx: usize,
    pane: &Pane,
    compare: &CompareResult,
    is_active: bool,
    is_split: bool,
) -> Element {
    let pane_id = pane.id;
    let folder_sizes_snap = state.read().folder_sizes.clone();
    let path_now = pane.path.clone();
    let crumbs = path_breadcrumbs(&path_now);
    let entries_snapshot: Vec<FsEntry> = pane.entries.clone();
    let selected_snapshot: HashSet<String> = pane.selected.clone();
    let loaded = entries_snapshot.len();
    let total_now = pane.total;
    let selected_count = selected_snapshot.len();
    let selected_bytes: u64 = entries_snapshot
        .iter()
        .filter(|e| selected_snapshot.contains(&e.path))
        .map(|e| e.size)
        .sum();
    let can_back = pane.history_idx > 0;
    let can_forward = pane.history_idx + 1 < pane.history.len();
    let can_up = parent_path(&path_now).is_some();
    let nas_offline = pane.load_error.as_deref().is_some_and(|err| {
        let low = err.to_ascii_lowercase();
        low.contains("offline")
            || low.contains("timed out")
            || low.contains("network")
            || low.contains("unreachable")
    });
    let is_loading = pane.loading;
    let is_loading_more = pane.loading_more;
    let error_now = pane.load_error.clone();
    let view_now = pane.view_mode;
    let sort_now = pane.sort_by.clone();
    let order_now = pane.sort_order.clone();
    let hidden_now = pane.show_hidden;
    let group_now = pane.group_by;
    let scroll_y = pane.scroll_top;
    let vh = pane.viewport_h;
    let vw = pane.viewport_w;
    let cols_style = pane.col_style();
    let col_widths = pane.col_widths;
    let address_id = format!("fs-address-input-{pane_id}");
    let content_id = format!("fs-content-{pane_id}");
    let address_value = pane.address_input.clone();
    let address_display = friendly_storage_path(&address_value);
    let address_raw_hint = path_now.clone();
    let next_cursor_now = pane.next_cursor.clone();
    let marks: &HashMap<String, &'static str> = if pane_idx == 0 {
        &compare.left_marks
    } else {
        &compare.right_marks
    };

    // ---- callbacks ----
    let api_nav = api.clone();
    let navigate = Callback::new(move |target: String| {
        navigate_pane(state, api_nav.clone(), tab_idx, pane_idx, target, true);
    });
    let api_hist = api.clone();
    let go_history = Callback::new(move |delta: i64| {
        go_history_pane(state, api_hist.clone(), tab_idx, pane_idx, delta);
    });
    let api_up = api.clone();
    let go_up = Callback::new(move |_: ()| {
        go_up_pane(state, api_up.clone(), tab_idx, pane_idx);
    });
    let api_refresh = api.clone();
    let refresh_cb = Callback::new(move |_: ()| {
        refresh_pane(state, api_refresh.clone(), tab_idx, pane_idx);
    });
    let api_sort = api.clone();
    let sort_click = Callback::new(move |col: String| {
        set_pane_sort(state, api_sort.clone(), tab_idx, pane_idx, &col);
    });
    let api_hidden = api.clone();
    let toggle_hidden_cb = Callback::new(move |_: ()| {
        toggle_pane_hidden(state, api_hidden.clone(), tab_idx, pane_idx);
    });
    let api_view = api.clone();
    let set_view = Callback::new(move |mode: ViewMode| {
        set_pane_view(state, tab_idx, pane_idx, mode);
        if mode == ViewMode::Columns {
            load_miller_columns(state, api_view.clone(), pane_id);
        }
    });
    let set_group = Callback::new(move |group: GroupBy| {
        set_pane_group(state, tab_idx, pane_idx, group);
    });
    let api_click = api.clone();
    let entry_click = Callback::new(move |(idx, ctrl, shift): (usize, bool, bool)| {
        let is_dir = state
            .read()
            .tabs
            .get(tab_idx)
            .and_then(|t| t.panes.get(pane_idx))
            .and_then(|p| p.entries.get(idx))
            .is_some_and(|e| e.is_dir);
        if is_dir && !ctrl && !shift {
            entry_open_pane(state, api_click.clone(), tab_idx, pane_idx, idx);
            return;
        }
        entry_click_pane(state, tab_idx, pane_idx, idx, ctrl, shift);
        if view_now == ViewMode::Columns {
            refresh_miller_preview(state, api_click.clone(), pane_id);
        }
    });
    let api_open = api.clone();
    let entry_open = Callback::new(move |idx: usize| {
        entry_open_pane(state, api_open.clone(), tab_idx, pane_idx, idx);
    });
    let api_more = api.clone();
    let load_more_cb = Callback::new(move |_: ()| {
        load_pane(state, api_more.clone(), tab_idx, pane_idx, true);
    });
    let set_address = Callback::new(move |val: String| {
        update_pane_by_id(state, pane_id, |p| p.address_input = val);
    });
    let start_resize = Callback::new(move |(col, start_x, start_w): (usize, f64, f64)| {
        ui.write().resizing = Some(ResizeState {
            pane_id,
            col,
            start_x,
            start_w,
        });
    });

    // ---- virtualization window ----
    // On narrow (mobile) viewports each row shows name + metadata sub-line, so use taller rows.
    let is_mobile_ws = vw > 0.0 && vw < 760.0;
    let details_row_h = if is_mobile_ws { DETAILS_ROW_H_MOBILE } else { DETAILS_ROW_H };
    let list_row_h = if is_mobile_ws { LIST_ROW_H_MOBILE } else { LIST_ROW_H };
    let details_start = (((scroll_y / details_row_h).floor() as isize) - OVERSCAN as isize)
        .max(0) as usize;
    let details_count = ((vh / details_row_h).ceil() as usize).max(1) + OVERSCAN * 2;
    let details_end = (details_start + details_count).min(loaded);
    let details_height = loaded as f64 * details_row_h;

    let list_start =
        (((scroll_y / list_row_h).floor() as isize) - OVERSCAN as isize).max(0) as usize;
    let list_count = ((vh / list_row_h).ceil() as usize).max(1) + OVERSCAN * 2;
    let list_end = (list_start + list_count).min(loaded);
    let list_height = loaded as f64 * list_row_h;

    let icon_cols = ((vw.max(ICON_CELL_W) / ICON_CELL_W).floor() as usize).max(1);
    let icon_rows = (loaded + icon_cols - 1) / icon_cols;
    let icon_row_start = (((scroll_y / ICON_CELL_H).floor() as isize) - 2).max(0) as usize;
    let icon_row_count = ((vh / ICON_CELL_H).ceil() as usize).max(1) + 4;
    let icon_row_end = (icon_row_start + icon_row_count).min(icon_rows);
    let icon_start_idx = (icon_row_start * icon_cols).min(loaded);
    let icon_end_idx = (icon_row_end * icon_cols).min(loaded);
    let icon_height = icon_rows as f64 * ICON_CELL_H;

    let sort_arrow = |col: &str| -> &'static str {
        if sort_now == col {
            if order_now == "desc" {
                " ▼"
            } else {
                " ▲"
            }
        } else {
            ""
        }
    };
    let name_arrow = sort_arrow("name");
    let size_arrow = sort_arrow("size");
    let type_arrow = sort_arrow("type");
    let modified_arrow = sort_arrow("modified");

    // ---- Miller (Columns) view data ----
    let miller_parents = pane.miller_parents.clone();
    let miller_preview = pane.miller_preview.clone();
    let current_col_title = path_display_name(&path_now);
    let miller_scroll = pane.miller_scroll;
    let miller_vh = pane.miller_vh.max(120.0);
    let miller_start = (((miller_scroll / MILLER_ROW_H).floor() as isize) - OVERSCAN as isize)
        .max(0) as usize;
    let miller_count = ((miller_vh / MILLER_ROW_H).ceil() as usize).max(1) + OVERSCAN * 2;
    let miller_end = (miller_start + miller_count).min(loaded);
    let miller_height = loaded as f64 * MILLER_ROW_H;
    let selected_entry: Option<FsEntry> = if selected_snapshot.len() == 1 {
        selected_snapshot
            .iter()
            .next()
            .and_then(|sel| entries_snapshot.iter().find(|e| &e.path == sel).cloned())
    } else {
        None
    };
    let selected_preview_dir: Option<String> = selected_entry
        .as_ref()
        .filter(|e| e.is_dir)
        .map(|e| e.path.clone());
    let preview_col: Option<MillerColumn> = selected_preview_dir.as_ref().map(|dir| {
        match &miller_preview {
            Some(col) if &col.path == dir => col.clone(),
            _ => MillerColumn {
                path: dir.clone(),
                entries: Vec::new(),
                loading: true,
                error: None,
            },
        }
    });
    let selected_preview_file: Option<FsEntry> = selected_entry
        .as_ref()
        .filter(|e| !e.is_dir)
        .cloned();

    // ---- grouped rows (non-virtualized; only when a grouping is selected) ----
    let grouped = group_now != GroupBy::None
        && view_now != ViewMode::Icons
        && view_now != ViewMode::Columns
        && view_now != ViewMode::Photos;
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    if grouped {
        for (i, e) in entries_snapshot.iter().enumerate() {
            let label = group_label_for(e, group_now);
            if let Some((_, list)) = groups.iter_mut().find(|(l, _)| *l == label) {
                list.push(i);
            } else {
                groups.push((label, vec![i]));
            }
        }
    }

    // ---- Photos Timeline groups (newest first, grouped by Year / Month) ----
    let mut photo_months: Vec<(i32, u32, String, Vec<usize>)> = Vec::new();
    if view_now == ViewMode::Photos {
        let mut photo_idx: Vec<usize> = entries_snapshot
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_dir && e.kind == "image")
            .map(|(i, _)| i)
            .collect();
        photo_idx.sort_by(|a, b| {
            let ma = entries_snapshot[*a].modified_ms;
            let mb = entries_snapshot[*b].modified_ms;
            mb.cmp(&ma)
                .then_with(|| entries_snapshot[*a].name.cmp(&entries_snapshot[*b].name))
        });
        for idx in photo_idx {
            let ms = entries_snapshot[idx].modified_ms;
            let (year, month) = year_month_from_ms(ms);
            if let Some(last) = photo_months.last_mut() {
                if last.0 == year && last.1 == month {
                    last.3.push(idx);
                    continue;
                }
            }
            photo_months.push((year, month, month_label(year, month), vec![idx]));
        }
    }
    let photo_count: usize = photo_months.iter().map(|(_, _, _, v)| v.len()).sum();

    let row_class = |entry: &FsEntry, base: &str| -> String {
        let mut c = base.to_string();
        if selected_snapshot.contains(&entry.path) {
            c.push_str(" selected");
        }
        if let Some(m) = marks.get(&entry.path) {
            c.push(' ');
            c.push_str(m);
        }
        c
    };
    let sel_mode = !selected_snapshot.is_empty();

    let pane_tag = if pane_idx == 0 { "Left" } else { "Right" };
    let api_scroll = api.clone();
    let api_miller_scroll = api.clone();

    rsx! {
        // Navigation + breadcrumbs
        div { class: "fs-nav-row",
            div { class: "fs-nav-buttons",
                if is_split {
                    span {
                        class: if is_active { "fs-pane-tag active" } else { "fs-pane-tag" },
                        "{pane_tag}"
                    }
                }
                button {
                    class: "icon-button sm",
                    r#type: "button",
                    title: "Back (Alt+Left)",
                    disabled: !can_back,
                    onclick: move |_| go_history.call(-1),
                    Icon { kind: IconKind::ChevronLeft, size: 16 }
                }
                button {
                    class: "icon-button sm",
                    r#type: "button",
                    title: "Forward (Alt+Right)",
                    disabled: !can_forward,
                    onclick: move |_| go_history.call(1),
                    Icon { kind: IconKind::ChevronRight, size: 16 }
                }
                button {
                    class: "icon-button sm",
                    r#type: "button",
                    title: "Up (Alt+Up)",
                    disabled: !can_up,
                    onclick: move |_| go_up.call(()),
                    Icon { kind: IconKind::ArrowUp, size: 16 }
                }
                button {
                    class: "icon-button sm",
                    r#type: "button",
                    title: "Refresh (F5)",
                    onclick: move |_| refresh_cb.call(()),
                    Icon { kind: IconKind::Refresh, size: 16 }
                }
            }
            div { class: "fs-breadcrumbs",
                for (i, (label, target)) in crumbs.iter().enumerate() {
                    {
                        let label = label.clone();
                        let target = target.clone();
                        let is_last = i + 1 == crumbs.len();
                        rsx! {
                            span { key: "crumb-{pane_id}-{i}-{target}", class: "fs-crumb-wrap",
                                if i > 0 {
                                    Icon { kind: IconKind::ChevronRight, size: 13, class: "fs-crumb-sep".to_string() }
                                }
                                button {
                                    class: if is_last { "fs-crumb current" } else { "fs-crumb" },
                                    r#type: "button",
                                    title: "{friendly_storage_path(&target)}",
                                    onclick: move |_| navigate.call(target.clone()),
                                    "{label}"
                                }
                            }
                        }
                    }
                }
            }
        }

        // Address bar + view controls
        div { class: "fs-address-row",
            div { class: "fs-address-wrap",
                Icon { kind: IconKind::Folder, size: 15, class: "fs-address-icon".to_string() }
                input {
                    id: "{address_id}",
                    class: "input fs-address-input",
                    r#type: "text",
                    spellcheck: "false",
                    autocomplete: "off",
                    placeholder: "Type a path and press Enter (Ctrl+L)",
                    value: "{address_display}",
                    oninput: move |e| {
                        let raw = raw_storage_input(&e.value(), &address_raw_hint);
                        set_address.call(raw);
                    },
                    onkeydown: move |e: KeyboardEvent| {
                        match e.key() {
                            Key::Enter => {
                                e.prevent_default();
                                e.stop_propagation();
                                let target = {
                                    let st = state.read();
                                    pane_by_id(&st, pane_id)
                                        .map(|p| p.address_input.trim().to_string())
                                        .unwrap_or_default()
                                };
                                if !target.is_empty() {
                                    navigate.call(target);
                                }
                            }
                            Key::Escape => {
                                e.stop_propagation();
                                let path = {
                                    let st = state.read();
                                    pane_by_id(&st, pane_id).map(|p| p.path.clone()).unwrap_or_default()
                                };
                                set_address.call(path);
                                focus_explorer();
                            }
                            _ => e.stop_propagation(),
                        }
                    },
                }
                if nas_offline {
                    span {
                        class: "fs-offline-chip",
                        title: "The NAS share is offline or unreachable. Check the server address and network.",
                        Icon { kind: IconKind::Alert, size: 12 }
                        "Offline"
                    }
                }
                button {
                    class: "fs-go-btn",
                    r#type: "button",
                    title: "Go to path",
                    onclick: move |_| {
                        let target = {
                            let st = state.read();
                            pane_by_id(&st, pane_id)
                                .map(|p| p.address_input.trim().to_string())
                                .unwrap_or_default()
                        };
                        if !target.is_empty() {
                            navigate.call(target);
                        }
                    },
                    "Go"
                }
            }
            div { class: "fs-view-toggle",
                button {
                    class: if view_now == ViewMode::Details { "fs-view-btn active" } else { "fs-view-btn" },
                    r#type: "button",
                    title: "Details view",
                    onclick: move |_| set_view.call(ViewMode::Details),
                    Icon { kind: IconKind::List, size: 15 }
                    span { "Details" }
                }
                button {
                    class: if view_now == ViewMode::List { "fs-view-btn active" } else { "fs-view-btn" },
                    r#type: "button",
                    title: "List view",
                    onclick: move |_| set_view.call(ViewMode::List),
                    Icon { kind: IconKind::Menu, size: 15 }
                    span { "List" }
                }
                button {
                    class: if view_now == ViewMode::Columns { "fs-view-btn active" } else { "fs-view-btn" },
                    r#type: "button",
                    title: "Columns (Miller) view",
                    onclick: move |_| set_view.call(ViewMode::Columns),
                    Icon { kind: IconKind::Layers, size: 15 }
                    span { "Columns" }
                }
                button {
                    class: if view_now == ViewMode::Icons { "fs-view-btn active" } else { "fs-view-btn" },
                    r#type: "button",
                    title: "Icons view",
                    onclick: move |_| set_view.call(ViewMode::Icons),
                    Icon { kind: IconKind::Grid, size: 15 }
                    span { "Icons" }
                }
                button {
                    class: if view_now == ViewMode::Photos { "fs-view-btn active" } else { "fs-view-btn" },
                    r#type: "button",
                    title: "Photos timeline view",
                    onclick: move |_| set_view.call(ViewMode::Photos),
                    Icon { kind: IconKind::Image, size: 15 }
                    span { "Photos" }
                }
            }
            select {
                class: "input fs-group-select",
                title: "Group by",
                disabled: view_now == ViewMode::Photos,
                value: "{group_now.as_str()}",
                onchange: move |e| set_group.call(GroupBy::from_str(&e.value())),
                option { value: "none", "Group: None" }
                option { value: "type", "Group: Type" }
                option { value: "modified", "Group: Date" }
            }
            button {
                class: if hidden_now { "fs-view-btn active" } else { "fs-view-btn" },
                r#type: "button",
                title: "Show hidden files (Ctrl+Shift+H)",
                onclick: move |_| toggle_hidden_cb.call(()),
                Icon { kind: IconKind::Eye, size: 15 }
                span { "Hidden" }
            }
        }

        // Content area (virtualized)
        div {
            id: "{content_id}",
            class: "fs-content",
            onmounted: move |e| {
                spawn(async move {
                    if let Ok(rect) = e.get_client_rect().await {
                        let (h, w) = (rect.size.height, rect.size.width);
                        update_pane_by_id(state, pane_id, |p| {
                            if h > 0.0 {
                                p.viewport_h = h;
                            }
                            if w > 0.0 {
                                p.viewport_w = w;
                            }
                        });
                    }
                });
            },
            onscroll: move |e: ScrollEvent| {
                let top = e.scroll_top();
                let ch = e.client_height() as f64;
                let cw = e.client_width() as f64;
                let near_bottom = top + ch >= e.scroll_height() as f64 - 400.0;
                let mut should_more = false;
                {
                    let mut st = state.write();
                    if let Some(p) = st.find_pane_mut(pane_id) {
                        p.scroll_top = top;
                        if ch > 0.0 {
                            p.viewport_h = ch;
                        }
                        if cw > 0.0 {
                            p.viewport_w = cw;
                        }
                        if near_bottom && p.next_cursor.is_some() && !p.loading && !p.loading_more {
                            should_more = true;
                        }
                    }
                }
                if should_more {
                    load_pane(state, api_scroll.clone(), tab_idx, pane_idx, true);
                }
            },
            if let Some(err) = error_now {
                div { class: "empty-panel fs-error-panel",
                    Icon { kind: IconKind::Alert, size: 32 }
                    p { "{err}" }
                    button {
                        class: "btn-secondary",
                        r#type: "button",
                        onclick: move |_| refresh_cb.call(()),
                        "Retry"
                    }
                }
            } else if is_loading && loaded == 0 {
                div { class: "empty-panel",
                    p { "Loading folder…" }
                }
            } else if loaded == 0 && view_now != ViewMode::Columns {
                div { class: "empty-panel",
                    Icon { kind: IconKind::Folder, size: 32 }
                    p { "This folder is empty." }
                    p { class: "fs-empty-hint", "Use Ctrl+Shift+N to create a folder or Ctrl+V to paste items here." }
                }
            } else if grouped {
                match view_now {
                    ViewMode::Details => rsx! {
                        div { class: "fs-details-head", style: "{cols_style}",
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-name", r#type: "button", onclick: move |_| sort_click.call("name".to_string()), "Name{name_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((0usize, e.client_coordinates().x, col_widths[0]));
                                    }
                                }
                            }
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-size", r#type: "button", onclick: move |_| sort_click.call("size".to_string()), "Size{size_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((1usize, e.client_coordinates().x, col_widths[1]));
                                    }
                                }
                            }
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-type", r#type: "button", onclick: move |_| sort_click.call("type".to_string()), "Type{type_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((2usize, e.client_coordinates().x, col_widths[2]));
                                    }
                                }
                            }
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-modified", r#type: "button", onclick: move |_| sort_click.call("modified".to_string()), "Modified{modified_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((3usize, e.client_coordinates().x, col_widths[3]));
                                    }
                                }
                            }
                        }
                        div { class: "fs-grouped",
                            for (label, idxs) in groups.iter() {
                                div { key: "grp-{pane_id}-{label}", class: "fs-group-head",
                                    span { "{label}" }
                                    span { class: "fs-group-count", "{idxs.len()}" }
                                }
                                for idx in idxs.iter() {
                                    {
                                        let idx = *idx;
                                        let entry = entries_snapshot[idx].clone();
                                        let cls = row_class(&entry, "fs-row fs-row-static");
                                        let row_style = format!("height: {details_row_h}px; {cols_style}");
                                        let size_txt = entry_size_label(&entry, &folder_sizes_snap, "—");
                                        let type_txt = type_label(&entry);
                                        let modified_txt = format_modified(entry.modified_ms);
                                        let sub_txt = if entry.is_dir {
                                            let n = entry.child_count;
                                            format!("{n} item{}", if n == 1 { "" } else { "s" })
                                        } else {
                                            String::new()
                                        };
                                        rsx! {
                                            div {
                                                key: "{entry.path}",
                                                class: "{cls}",
                                                style: "{row_style}",
                                                onclick: move |e: MouseEvent| {
                                                    let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                    let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                    entry_click.call((idx, ctrl, shift));
                                                },
                                                ondoubleclick: move |_| entry_open.call(idx),
                                                div { class: "fs-col fs-col-name",
                                                    Icon { kind: kind_icon(&entry.kind, entry.is_dir), size: 16 }
                                                    span { class: "fs-entry-name", "{entry.name}" }
                                                    if !sub_txt.is_empty() {
                                                        span { class: "fs-entry-sub", "{sub_txt}" }
                                                    }
                                                }
                                                div { class: "fs-col fs-col-size", "{size_txt}" }
                                                div { class: "fs-col fs-col-type", "{type_txt}" }
                                                div { class: "fs-col fs-col-modified", "{modified_txt}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    ViewMode::List => rsx! {
                        div { class: "fs-grouped",
                            for (label, idxs) in groups.iter() {
                                div { key: "grp-{pane_id}-{label}", class: "fs-group-head",
                                    span { "{label}" }
                                    span { class: "fs-group-count", "{idxs.len()}" }
                                }
                                for idx in idxs.iter() {
                                    {
                                        let idx = *idx;
                                        let entry = entries_snapshot[idx].clone();
                                        let cls = row_class(&entry, "fs-list-row fs-row-static");
                                        let row_style = format!("height: {list_row_h}px;");
                                        let size_txt = entry_size_label(&entry, &folder_sizes_snap, "—");
                                        let modified_txt = format_modified(entry.modified_ms);
                                        let sub_txt = if entry.is_dir {
                                            let n = entry.child_count;
                                            format!("{n} item{}", if n == 1 { "" } else { "s" })
                                        } else {
                                            String::new()
                                        };
                                        rsx! {
                                            div {
                                                key: "{entry.path}",
                                                class: "{cls}",
                                                style: "{row_style}",
                                                onclick: move |e: MouseEvent| {
                                                    let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                    let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                    entry_click.call((idx, ctrl, shift));
                                                },
                                                ondoubleclick: move |_| entry_open.call(idx),
                                                div { class: "fs-list-name",
                                                    Icon { kind: kind_icon(&entry.kind, entry.is_dir), size: 17 }
                                                    span { class: "fs-entry-name", "{entry.name}" }
                                                    if !sub_txt.is_empty() {
                                                        span { class: "fs-entry-sub", "{sub_txt}" }
                                                    }
                                                }
                                                div { class: "fs-list-size", "{size_txt}" }
                                                div { class: "fs-list-modified", "{modified_txt}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    ViewMode::Icons | ViewMode::Columns | ViewMode::Photos => rsx! {},
                }
            } else {
                match view_now {
                    ViewMode::Details => rsx! {
                        div { class: "fs-details-head", style: "{cols_style}",
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-name", r#type: "button", onclick: move |_| sort_click.call("name".to_string()), "Name{name_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((0usize, e.client_coordinates().x, col_widths[0]));
                                    }
                                }
                            }
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-size", r#type: "button", onclick: move |_| sort_click.call("size".to_string()), "Size{size_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((1usize, e.client_coordinates().x, col_widths[1]));
                                    }
                                }
                            }
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-type", r#type: "button", onclick: move |_| sort_click.call("type".to_string()), "Type{type_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((2usize, e.client_coordinates().x, col_widths[2]));
                                    }
                                }
                            }
                            div { class: "fs-col-head",
                                button { class: "fs-col fs-col-modified", r#type: "button", onclick: move |_| sort_click.call("modified".to_string()), "Modified{modified_arrow}" }
                                div { class: "fs-col-resizer", title: "Drag to resize column",
                                    onmousedown: move |e: MouseEvent| {
                                        e.stop_propagation();
                                        start_resize.call((3usize, e.client_coordinates().x, col_widths[3]));
                                    }
                                }
                            }
                        }
                        div { class: "fs-vscroll", style: "height: {details_height}px;",
                            for idx in details_start..details_end {
                                {
                                    let entry = entries_snapshot[idx].clone();
                                    let cls = row_class(&entry, "fs-row");
                                    let row_style = format!(
                                        "transform: translateY({}px); height: {details_row_h}px; {cols_style}",
                                        idx as f64 * details_row_h
                                    );
                                    let size_txt = entry_size_label(&entry, &folder_sizes_snap, "—");
                                    let type_txt = type_label(&entry);
                                    let modified_txt = format_modified(entry.modified_ms);
                                    let dmy_txt = {
                                        if entry.modified_ms == 0 {
                                            String::new()
                                        } else {
                                            let z = (entry.modified_ms / 86_400_000) as i64 + 719_468;
                                            let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
                                            let doe = (z - era * 146_097) as u64;
                                            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
                                            let y = yoe as i64 + era * 400;
                                            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
                                            let mp = (5 * doy + 2) / 153;
                                            let d = doy - (153 * mp + 2) / 5 + 1;
                                            let m = if mp < 10 { mp + 3 } else { mp - 9 };
                                            let y_adj = if m <= 2 { y + 1 } else { y };
                                            format!("{d:02}/{m:02}/{y_adj}")
                                        }
                                    };
                                    let sub_mobile = {
                                        let mut parts: Vec<String> = Vec::new();
                                        if entry.is_dir {
                                            let n = entry.child_count;
                                            parts.push(format!(
                                                "{n} item{}",
                                                if n == 1 { "" } else { "s" }
                                            ));
                                        }
                                        if size_txt != "-" && !size_txt.is_empty() {
                                            parts.push(size_txt.clone());
                                        }
                                        if !dmy_txt.is_empty() {
                                            parts.push(dmy_txt);
                                        }
                                        parts.join(" | ")
                                    };
                                    let is_checked = selected_snapshot.contains(&entry.path);
                                    rsx! {
                                        div {
                                            key: "{entry.path}",
                                            class: "{cls}",
                                            style: "{row_style}",
                                            onclick: move |e: MouseEvent| {
                                                let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                entry_click.call((idx, ctrl, shift));
                                            },
                                            ondoubleclick: move |_| entry_open.call(idx),
                                            div { class: "fs-col fs-col-name",
                                                Icon { kind: kind_icon(&entry.kind, entry.is_dir), size: 22 }
                                                div { class: "fs-entry-text-stack",
                                                    span { class: "fs-entry-name", "{entry.name}" }
                                                    if !sub_mobile.is_empty() {
                                                        span { class: "fs-entry-sub-mobile", "{sub_mobile}" }
                                                    }
                                                }
                                            }
                                            div { class: "fs-col fs-col-size", "{size_txt}" }
                                            div { class: "fs-col fs-col-type", "{type_txt}" }
                                            div { class: "fs-col fs-col-modified", "{modified_txt}" }
                                            if sel_mode {
                                                button {
                                                    class: if is_checked { "fs-row-check is-checked" } else { "fs-row-check" },
                                                    r#type: "button",
                                                    aria_label: if is_checked { "Deselect item" } else { "Select item" },
                                                    onclick: move |e: MouseEvent| {
                                                        e.stop_propagation();
                                                        entry_click.call((idx, true, false));
                                                    },
                                                    if is_checked {
                                                        Icon { kind: IconKind::Check, size: 13 }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    ViewMode::List => rsx! {
                        div { class: "fs-vscroll", style: "height: {list_height}px;",
                            for idx in list_start..list_end {
                                {
                                    let entry = entries_snapshot[idx].clone();
                                    let cls = row_class(&entry, "fs-list-row");
                                    let row_style = format!(
                                        "transform: translateY({}px); height: {list_row_h}px;",
                                        idx as f64 * list_row_h
                                    );
                                    let size_txt = entry_size_label(&entry, &folder_sizes_snap, "—");
                                    let modified_txt = format_modified(entry.modified_ms);
                                    let sub_txt = if entry.is_dir {
                                        let n = entry.child_count;
                                        format!("{n} item{}", if n == 1 { "" } else { "s" })
                                    } else {
                                        String::new()
                                    };
                                    let is_checked = selected_snapshot.contains(&entry.path);
                                    rsx! {
                                        div {
                                            key: "{entry.path}",
                                            class: "{cls}",
                                            style: "{row_style}",
                                            onclick: move |e: MouseEvent| {
                                                let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                entry_click.call((idx, ctrl, shift));
                                            },
                                            ondoubleclick: move |_| entry_open.call(idx),
                                            div { class: "fs-list-name",
                                                Icon { kind: kind_icon(&entry.kind, entry.is_dir), size: 17 }
                                                span { class: "fs-entry-name", "{entry.name}" }
                                                if !sub_txt.is_empty() {
                                                    span { class: "fs-entry-sub", "{sub_txt}" }
                                                }
                                            }
                                            div { class: "fs-list-size", "{size_txt}" }
                                            div { class: "fs-list-modified", "{modified_txt}" }
                                            if sel_mode {
                                                button {
                                                    class: if is_checked { "fs-row-check is-checked" } else { "fs-row-check" },
                                                    r#type: "button",
                                                    aria_label: if is_checked { "Deselect item" } else { "Select item" },
                                                    onclick: move |e: MouseEvent| {
                                                        e.stop_propagation();
                                                        entry_click.call((idx, true, false));
                                                    },
                                                    if is_checked {
                                                        Icon { kind: IconKind::Check, size: 13 }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    ViewMode::Columns => rsx! {
                        div { class: "fs-miller",
                            for (ci, col) in miller_parents.iter().enumerate() {
                                {
                                    let next_path_owned = if ci + 1 < miller_parents.len() {
                                        miller_parents[ci + 1].path.clone()
                                    } else {
                                        path_now.clone()
                                    };
                                    render_miller_column(
                                        state,
                                        col,
                                        Some(next_path_owned.as_str()),
                                        navigate.clone(),
                                    )
                                }
                            }
                            div { key: "miller-current-{pane_id}", class: "fs-miller-col current",
                                div { class: "fs-miller-col-head", title: "{friendly_storage_path(&path_now)}", span { "{current_col_title}" } }
                                div {
                                    class: "fs-miller-col-body fs-miller-scroll",
                                    onmounted: move |e| {
                                        spawn(async move {
                                            if let Ok(rect) = e.get_client_rect().await {
                                                let h = rect.size.height;
                                                update_pane_by_id(state, pane_id, |p| {
                                                    if h > 0.0 {
                                                        p.miller_vh = h;
                                                    }
                                                });
                                            }
                                        });
                                    },
                                    onscroll: move |e: ScrollEvent| {
                                        let top = e.scroll_top();
                                        let ch = e.client_height() as f64;
                                        let near_bottom = top + ch >= e.scroll_height() as f64 - 400.0;
                                        let mut should_more = false;
                                        {
                                            let mut st = state.write();
                                            if let Some(p) = st.find_pane_mut(pane_id) {
                                                p.miller_scroll = top;
                                                if ch > 0.0 {
                                                    p.miller_vh = ch;
                                                }
                                                if near_bottom
                                                    && p.next_cursor.is_some()
                                                    && !p.loading
                                                    && !p.loading_more
                                                {
                                                    should_more = true;
                                                }
                                            }
                                        }
                                        if should_more {
                                            load_pane(
                                                state,
                                                api_miller_scroll.clone(),
                                                tab_idx,
                                                pane_idx,
                                                true,
                                            );
                                        }
                                    },
                                    if loaded == 0 {
                                        div { class: "fs-miller-empty", "Empty folder" }
                                    }
                                    div { class: "fs-miller-scroll-inner", style: "height: {miller_height}px;",
                                        for idx in miller_start..miller_end {
                                            {
                                                let entry = entries_snapshot[idx].clone();
                                                let cls = row_class(&entry, "fs-miller-row fs-miller-row-abs");
                                                let row_style = format!(
                                                    "transform: translateY({}px); height: {MILLER_ROW_H}px;",
                                                    idx as f64 * MILLER_ROW_H
                                                );
                                                let size_txt = entry_size_label(&entry, &folder_sizes_snap, "");
                                                rsx! {
                                                    div {
                                                        key: "{entry.path}",
                                                        class: "{cls}",
                                                        style: "{row_style}",
                                                        title: "{friendly_storage_path(&entry.path)}",
                                                        onclick: move |e: MouseEvent| {
                                                            let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                            let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                            entry_click.call((idx, ctrl, shift));
                                                        },
                                                        ondoubleclick: move |_| entry_open.call(idx),
                                                        Icon { kind: kind_icon(&entry.kind, entry.is_dir), size: 15 }
                                                        span { class: "fs-miller-name", "{entry.name}" }
                                                        if entry.is_dir {
                                                            Icon { kind: IconKind::ChevronRight, size: 13, class: "fs-miller-chevron".to_string() }
                                                        } else {
                                                            span { class: "fs-miller-size", "{size_txt}" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            {render_miller_preview(
                                state,
                                selected_preview_dir.as_deref(),
                                preview_col.as_ref(),
                                selected_preview_file.as_ref(),
                                navigate.clone(),
                            )}
                        }
                    },
                    ViewMode::Photos => rsx! {
                        if photo_count == 0 {
                            div { class: "empty-panel fs-photo-empty",
                                Icon { kind: IconKind::Image, size: 32 }
                                p { "No photos in this folder." }
                                p { class: "fs-empty-hint", "Photos timeline shows image files in this folder." }
                            }
                        } else {
                            div { class: "fs-photo-timeline",
                                div { class: "fs-photo-groups",
                                    for (mi, (year, month, label, idxs)) in photo_months.iter().enumerate() {
                                        {
                                            let show_year = mi == 0 || photo_months[mi - 1].0 != *year;
                                            let year_label = if *year == 0 { "Unknown date".to_string() } else { format!("{year}") };
                                            let month_id = format!("fs-photo-{pane_id}-{year}-{month:02}");
                                            let month_count = idxs.len();
                                            rsx! {
                                                div { key: "photo-month-{year}-{month}", class: "fs-photo-month",
                                                    if show_year {
                                                        div { class: "fs-photo-year-head",
                                                            span { "{year_label}" }
                                                        }
                                                    }
                                                    div {
                                                        id: "{month_id}",
                                                        class: "fs-photo-month-head",
                                                        span { "{label}" }
                                                        span { class: "fs-photo-month-count", "{month_count}" }
                                                    }
                                                    div { class: "fs-photos-masonry",
                                                        for idx in idxs.iter() {
                                                            {
                                                                let idx = *idx;
                                                                let entry = entries_snapshot[idx].clone();
                                                                let cls = row_class(&entry, "fs-photo-card");
                                                                let thumb_url = api.fs_thumbnail_url(&entry.path, 512, entry.modified_ms);
                                                                let alt = entry.name.clone();
                                                                let modified_txt = format_modified(entry.modified_ms);
                                                                let size_txt = format_bytes(entry.size);
                                                                rsx! {
                                                                    div {
                                                                        key: "{entry.path}",
                                                                        class: "{cls}",
                                                                        title: "{friendly_storage_path(&entry.path)}",
                                                                        onclick: move |e: MouseEvent| {
                                                                            let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                                            let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                                            entry_click.call((idx, ctrl, shift));
                                                                        },
                                                                        ondoubleclick: move |_| entry_open.call(idx),
                                                                        div { class: "fs-photo-frame",
                                                                            FsPhotoImage { url: thumb_url, alt: alt.clone() }
                                                                        }
                                                                        div { class: "fs-photo-caption",
                                                                            div { class: "fs-photo-name", title: "{entry.name}", "{entry.name}" }
                                                                            div { class: "fs-photo-meta",
                                                                                span { "{modified_txt}" }
                                                                                span { "{size_txt}" }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                div { class: "fs-photo-scrubber", aria_label: "Timeline jump",
                                    for (year, month, label, idxs) in photo_months.iter() {
                                        {
                                            let month_id = format!("fs-photo-{pane_id}-{year}-{month:02}");
                                            let short = month_short_label(*year, *month);
                                            let tip = format!("{label} ({})", idxs.len());
                                            rsx! {
                                                button {
                                                    key: "scrub-{year}-{month}",
                                                    class: "fs-photo-scrub-btn",
                                                    r#type: "button",
                                                    title: "{tip}",
                                                    onclick: move |_| {
                                                        let id = month_id.clone();
                                                        let scroller = format!("fs-content-{pane_id}");
                                                        let _ = document::eval(&format!(
                                                            "(() => {{ const c = document.getElementById('{scroller}'); const el = document.getElementById('{id}'); if (!c || !el) return; const top = c.scrollTop + (el.getBoundingClientRect().top - c.getBoundingClientRect().top) - 44; c.scrollTo({{ top: Math.max(0, top), behavior: 'smooth' }}); }})()"
                                                        ));
                                                    },
                                                    "{short}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    ViewMode::Icons => rsx! {
                        div { class: "fs-vscroll fs-icons-canvas", style: "height: {icon_height}px;",
                            for idx in icon_start_idx..icon_end_idx {
                                {
                                    let entry = entries_snapshot[idx].clone();
                                    let cls = row_class(&entry, "fs-icon-cell");
                                    let col = idx % icon_cols;
                                    let row = idx / icon_cols;
                                    let cell_style = format!(
                                        "left: {}px; top: {}px; width: {}px; height: {}px;",
                                        col as f64 * ICON_CELL_W,
                                        row as f64 * ICON_CELL_H,
                                        ICON_CELL_W - 8.0,
                                        ICON_CELL_H - 8.0
                                    );
                                    let size_txt = entry_size_label(&entry, &folder_sizes_snap, "");
                                    let sub_txt = if entry.is_dir {
                                        let n = entry.child_count;
                                        format!("{n} item{}", if n == 1 { "" } else { "s" })
                                    } else {
                                        String::new()
                                    };
                                    let thumb_url = if !entry.is_dir && matches!(entry.kind.as_str(), "image" | "video") {
                                        api.fs_thumbnail_url(&entry.path, 256, entry.modified_ms)
                                    } else {
                                        String::new()
                                    };
                                    let thumb_kind = entry.kind.clone();
                                    let thumb_is_dir = entry.is_dir;
                                    rsx! {
                                        div {
                                            key: "{entry.path}",
                                            class: "{cls}",
                                            style: "{cell_style}",
                                            title: "{friendly_storage_path(&entry.path)}",
                                            onclick: move |e: MouseEvent| {
                                                let ctrl = e.modifiers().contains(Modifiers::CONTROL) || e.modifiers().contains(Modifiers::META);
                                                let shift = e.modifiers().contains(Modifiers::SHIFT);
                                                entry_click.call((idx, ctrl, shift));
                                            },
                                            ondoubleclick: move |_| entry_open.call(idx),
                                            FsThumb {
                                                url: thumb_url,
                                                kind: thumb_kind,
                                                is_dir: thumb_is_dir,
                                                icon_size: 34,
                                            }
                                            div { class: "fs-icon-name", "{entry.name}" }
                                            if !sub_txt.is_empty() {
                                                div { class: "fs-icon-sub", "{sub_txt}" }
                                            }
                                            if !size_txt.is_empty() {
                                                div { class: "fs-icon-size", "{size_txt}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
            }
            if is_loading_more {
                div { class: "fs-load-more", "Loading more items…" }
            }
        }

        // Status bar
        div { class: "fs-status-bar",
            span {
                if is_loading {
                    "Loading…"
                } else if loaded < total_now {
                    "{loaded} of {total_now} items"
                } else {
                    "{total_now} item(s)"
                }
            }
            if selected_count > 0 {
                span { class: "fs-status-sep", "·" }
                span { "{selected_count} selected ({format_bytes(selected_bytes)})" }
            }
            span { class: "fs-status-spacer" }
            if let Some(cursor) = next_cursor_now {
                button {
                    class: "fs-link-btn",
                    r#type: "button",
                    disabled: is_loading_more,
                    onclick: move |_| load_more_cb.call(()),
                    if is_loading_more { "Loading…" } else { "Load more" }
                }
                span { class: "fs-status-hint", "cursor {cursor}" }
            }
        }
    }
}

