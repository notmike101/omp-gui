use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use eframe::egui;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{Selection, SideTab};

pub(super) fn data_dir() -> Option<PathBuf> {
    std::env::var_os("OMP_GUI_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("OMP GUI")))
        .filter(|p| p.is_absolute())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Draft {
    pub text: String,
    #[serde(default)]
    pub images: Vec<Attachment>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Attachment {
    pub name: String,
    pub data: String,
    pub mime: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Position {
    pub row: usize,
    pub within: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Accessibility {
    pub high_contrast: bool,
    pub reduced_motion: bool,
}

impl Accessibility {
    pub fn with_system(self, system: Self) -> Self {
        Self {
            high_contrast: self.high_contrast || system.high_contrast,
            reduced_motion: self.reduced_motion || system.reduced_motion,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct RootView {
    pub session: Option<String>,
    pub side_tab: SideTab,
    pub event_log: bool,
    pub staged: bool,
    pub split_diff: bool,
    pub file_path: String,
    pub editor_line: u32,
    pub review_file: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ViewState {
    pub theme: Theme,
    pub accessibility: Accessibility,
    pub root_views: HashMap<String, RootView>,
    pub selected: Selection,
    pub session: Option<String>,
    pub navigator_open: bool,
    pub side_open: bool,
    pub side_tab: SideTab,
    pub event_log: bool,
    pub staged: bool,
    pub split_diff: bool,
    pub scroll: HashMap<String, Position>,
    pub event_scroll: HashMap<String, f32>,
    pub navigator_scroll: f32,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            accessibility: Accessibility::default(),
            root_views: HashMap::new(),
            selected: Selection::default(),
            session: None,
            navigator_open: true,
            side_open: true,
            side_tab: SideTab::Review,
            event_log: false,
            staged: false,
            split_diff: false,
            scroll: HashMap::new(),
            event_scroll: HashMap::new(),
            navigator_scroll: 0.0,
        }
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ClientState {
    pub view: ViewState,
    pub drafts: HashMap<String, Draft>,
    pub shared_drafts: HashMap<String, super::shared_draft::Revision>,
}

pub(super) struct StateStore(Connection);

impl StateStore {
    pub fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let db = Connection::open(dir.join("desktop.db")).map_err(|e| e.to_string())?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS desktop_state (id INTEGER PRIMARY KEY CHECK (id = 1), state BLOB NOT NULL)",
        ).map_err(|e| e.to_string())?;
        Ok(Self(db))
    }

    pub fn load(&self) -> Result<Option<ClientState>, String> {
        let bytes: Option<Vec<u8>> = self
            .0
            .query_row("SELECT state FROM desktop_state WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        bytes
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
            .transpose()
    }

    pub fn save(&mut self, state: &ClientState) -> Result<(), String> {
        let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        self.0.execute(
            "INSERT INTO desktop_state (id, state) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET state = excluded.state",
            [bytes],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }
}
