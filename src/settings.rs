use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 20;

/// Tool windows of a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Panel {
    Files,
    Changes,
    History,
    Viewer,
}

impl Panel {
    pub const ALL: [Self; 4] = [Self::Files, Self::Changes, Self::History, Self::Viewer];

    /// Lists take a column each. The others share what is left, one above the other.
    pub fn is_column(self) -> bool {
        matches!(self, Self::Files | Self::Changes)
    }
}

/// Arrangement of the interface, the same for every repository.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub order: Vec<Panel>,
    pub open: Vec<Panel>,
    pub files_width: f32,
    pub changes_width: f32,
    pub branches_width: f32,
    pub details_width: f32,
    /// Part of the height given to the history while the viewer is open.
    pub history_share: f32,
    pub has_branches: bool,
    pub is_files_flat: bool,
    pub is_changes_flat: bool,
    pub is_details_flat: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            order: Panel::ALL.to_vec(),
            open: vec![Panel::Changes, Panel::History],
            files_width: 280.,
            changes_width: 350.,
            branches_width: 210.,
            details_width: 290.,
            history_share: 0.5,
            has_branches: true,
            is_files_flat: false,
            is_changes_flat: false,
            is_details_flat: false,
        }
    }
}

impl Layout {
    pub fn is_open(&self, panel: Panel) -> bool {
        self.open.contains(&panel)
    }

    pub fn set_open(&mut self, panel: Panel, is_open: bool) {
        self.open.retain(|open| *open != panel);
        if is_open {
            self.open.push(panel);
        }
    }

    /// Puts a panel where another one is, pushing that one aside.
    pub fn move_panel(&mut self, moved: Panel, target: Panel) {
        let positions = [moved, target].map(|panel| self.order.iter().position(|other| *other == panel));
        if let [Some(from), Some(to)] = positions {
            let panel: Panel = self.order.remove(from);
            self.order.insert(to, panel);
        }
    }

    /// Repairs an arrangement read from disk. No file is open yet, so neither is the viewer.
    fn restored(mut self) -> Self {
        let mut order: Vec<Panel> = Vec::with_capacity(Panel::ALL.len());
        for panel in self.order.iter().copied().chain(Panel::ALL) {
            if !order.contains(&panel) {
                order.push(panel);
            }
        }
        self.order = order;
        self.set_open(Panel::Viewer, false);
        self
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub open: Vec<PathBuf>,
    pub active: usize,
    pub recent: Vec<PathBuf>,
    /// x, y, width, height in logical pixels.
    pub window: Option<[f32; 4]>,
    pub maximized: bool,
    pub layout: Layout,
}

impl Settings {
    /// Folder of everything the application stores for the user.
    pub fn directory() -> Option<PathBuf> {
        let base: PathBuf = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        Some(base.join("MxGitViewer"))
    }

    fn file() -> Option<PathBuf> {
        Some(Self::directory()?.join("settings.json"))
    }

    pub fn load() -> Self {
        let settings: Self = Self::file()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        Self { layout: settings.layout.restored(), ..settings }
    }

    pub fn save(&self) -> Result<()> {
        let Some(file) = Self::file() else { return Ok(()) };
        crate::changelists::write_atomically(&file, &serde_json::to_vec_pretty(self)?)
    }

    pub fn remember(&mut self, path: &Path) {
        self.recent.retain(|recent| recent != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(MAX_RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_take_the_place_of_the_one_they_are_dropped_on() {
        let mut layout: Layout = Layout::default();
        layout.move_panel(Panel::Files, Panel::History);
        assert_eq!(layout.order, [Panel::Changes, Panel::History, Panel::Files, Panel::Viewer]);
        layout.move_panel(Panel::Viewer, Panel::Changes);
        assert_eq!(layout.order, [Panel::Viewer, Panel::Changes, Panel::History, Panel::Files]);
    }

    #[test]
    fn a_saved_layout_gets_its_missing_panels_back() -> Result<()> {
        let layout: Layout = serde_json::from_str(r#"{"order":["History","History"],"open":["Viewer","Files"]}"#)?;
        let layout: Layout = layout.restored();
        assert_eq!(layout.order, [Panel::History, Panel::Files, Panel::Changes, Panel::Viewer]);
        assert_eq!(layout.open, [Panel::Files]);
        Ok(())
    }
}
