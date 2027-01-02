//! File Manager pane layout constants, view/sort/compare enums, and per-folder preferences.

use serde::{Deserialize, Serialize};

use crate::api::types::FsEntry;
use crate::components::update_modal::{read_local_pref, write_local_pref};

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
    pub(super) fn to_widths(&self) -> [f64; 4] {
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
