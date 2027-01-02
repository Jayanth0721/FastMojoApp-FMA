//! Core state models for the File Manager explorer: Pane, Tab, ExplorerState,
//! ModalKind, BatchState, ResizeState, and UiState.

use std::collections::{HashMap, HashSet};

use crate::api::types::{
    FsBatchRenameResponse, FsEntry, FsIndexStatus, FsJob, FsJournalInfo, FsRoot,
    FsShelfConvertItem, FsShelfItem, FsShelfTransferResponse,
};
use super::fs_pane_prefs::*;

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

