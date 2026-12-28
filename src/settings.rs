use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 20;

/// Tool windows of a repository, around its open files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Panel {
    Files,
    Changes,
    History,
}

impl Panel {
    pub const ALL: [Self; 3] = [Self::Files, Self::Changes, Self::History];
}

/// Where the button of a panel is, which decides where the panel opens. One panel at a time in each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zone {
    /// Column on the left.
    LeftTop,
    /// Row under everything else.
    LeftBottom,
    /// Column on the right.
    RightTop,
}

impl Zone {
    pub const ALL: [Self; 3] = [Self::LeftTop, Self::LeftBottom, Self::RightTop];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepositorySwitcher {
    #[default]
    Tabs,
    Menu,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionsPlace {
    #[default]
    Center,
    Right,
}

/// Arrangement of the interface, the same for every repository.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Zone of every panel, in the order of their buttons.
    pub placement: Vec<(Panel, Zone)>,
    pub shown: Vec<Panel>,
    pub left_width: f32,
    pub right_width: f32,
    /// Part of the height given to the panel at the bottom.
    pub bottom_share: f32,
    pub branches_width: f32,
    pub details_width: f32,
    /// Parts of the height of a history shown in a column.
    pub branches_share: f32,
    pub details_share: f32,
    /// Part of the width given to the commit message when it is beside the changes.
    pub message_share: f32,
    pub has_branches: bool,
    pub has_hidden_files: bool,
    pub is_files_flat: bool,
    pub is_changes_flat: bool,
    pub is_details_flat: bool,
    pub is_picker_flat: bool,
    #[serde(alias = "project_switcher")]
    pub repository_switcher: RepositorySwitcher,
    pub actions_place: ActionsPlace,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            placement: vec![
                (Panel::Files, Zone::LeftTop),
                (Panel::Changes, Zone::LeftTop),
                (Panel::History, Zone::LeftBottom),
            ],
            shown: vec![Panel::Changes, Panel::History],
            left_width: 350.,
            right_width: 350.,
            bottom_share: 0.45,
            branches_width: 210.,
            details_width: 290.,
            branches_share: 0.25,
            details_share: 0.35,
            message_share: 0.38,
            has_branches: true,
            has_hidden_files: true,
            is_files_flat: false,
            is_changes_flat: false,
            is_details_flat: false,
            is_picker_flat: false,
            repository_switcher: RepositorySwitcher::default(),
            actions_place: ActionsPlace::default(),
        }
    }
}

impl Layout {
    pub fn is_open(&self, panel: Panel) -> bool {
        self.shown.contains(&panel)
    }

    pub fn zone_of(&self, panel: Panel) -> Zone {
        self.placement.iter().find(|(other, _)| *other == panel).map_or(Zone::LeftTop, |(_, zone)| *zone)
    }

    /// Panels with their button in a zone.
    pub fn panels_in(&self, zone: Zone) -> impl Iterator<Item = Panel> + '_ {
        self.placement.iter().filter(move |(_, other)| *other == zone).map(|(panel, _)| *panel)
    }

    pub fn shown_in(&self, zone: Zone) -> Option<Panel> {
        self.panels_in(zone).find(|&panel| self.is_open(panel))
    }

    /// Opening a panel closes the one that has its place.
    pub fn set_open(&mut self, panel: Panel, is_open: bool) {
        self.shown.retain(|open| *open != panel);
        if !is_open { return; }
        let replaced: Option<Panel> = self.shown_in(self.zone_of(panel));
        self.shown.retain(|open| Some(*open) != replaced);
        self.shown.push(panel);
    }

    /// Whether dropping a panel on another one puts it after, rather than before.
    pub fn goes_after(&self, moved: Panel, target: Panel) -> bool {
        let position = |panel: Panel| self.placement.iter().position(|(other, _)| *other == panel);
        self.zone_of(moved) == self.zone_of(target) && position(moved) < position(target)
    }

    /// Moves a panel to a zone, next to another one or at the end. It stays open if it was.
    pub fn move_panel(&mut self, moved: Panel, zone: Zone, target: Option<Panel>) {
        if target == Some(moved) { return; }
        let is_open: bool = self.is_open(moved);
        let is_after: bool = target.is_none_or(|target| self.goes_after(moved, target));
        self.placement.retain(|(panel, _)| *panel != moved);
        let position: usize = target
            .and_then(|target| self.placement.iter().position(|(panel, _)| *panel == target))
            .map_or(self.placement.len(), |position| position + usize::from(is_after));
        self.placement.insert(position, (moved, zone));
        self.set_open(moved, is_open);
    }

    /// Repairs an arrangement read from disk.
    fn restored(mut self) -> Self {
        let mut placement: Vec<(Panel, Zone)> = Vec::with_capacity(Panel::ALL.len());
        for (panel, zone) in self.placement.drain(..).chain(Self::default().placement) {
            if !placement.iter().any(|(other, _)| *other == panel) {
                placement.push((panel, zone));
            }
        }
        self.placement = placement;
        for panel in std::mem::take(&mut self.shown) {
            self.set_open(panel, true);
        }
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

    /// Deletes everything stored for the user, and what was stored in the Git directory of known repositories.
    pub fn erase(repositories: &[PathBuf]) -> Result<()> {
        let stored = repositories.iter().filter_map(|repository| crate::git::storage_of(repository));
        for directory in stored.chain(Self::directory()) {
            match std::fs::remove_dir_all(&directory) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error).with_context(|| format!("Cannot delete {}", directory.display()));
                }
                _ => {}
            }
        }
        Ok(())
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
    fn a_zone_shows_one_panel_at_a_time() {
        let mut layout: Layout = Layout::default();
        layout.set_open(Panel::Files, true);
        assert_eq!(layout.shown, [Panel::History, Panel::Files]);
        layout.move_panel(Panel::Files, Zone::LeftBottom, None);
        assert_eq!((layout.shown_in(Zone::LeftTop), layout.shown_in(Zone::LeftBottom)), (None, Some(Panel::Files)));
        layout.move_panel(Panel::Changes, Zone::LeftBottom, None);
        assert_eq!(layout.shown, [Panel::Files]);
    }

    #[test]
    fn buttons_go_where_they_are_dropped() {
        let mut layout: Layout = Layout::default();
        layout.move_panel(Panel::Files, Zone::LeftTop, Some(Panel::Changes));
        assert_eq!(layout.panels_in(Zone::LeftTop).collect::<Vec<Panel>>(), [Panel::Changes, Panel::Files]);
        layout.move_panel(Panel::Files, Zone::LeftTop, Some(Panel::Changes));
        assert_eq!(layout.panels_in(Zone::LeftTop).collect::<Vec<Panel>>(), [Panel::Files, Panel::Changes]);
        layout.move_panel(Panel::History, Zone::LeftTop, Some(Panel::Changes));
        assert_eq!(layout.panels_in(Zone::LeftTop).collect::<Vec<Panel>>(), [Panel::Files, Panel::History, Panel::Changes]);
        assert_eq!(layout.shown, [Panel::History]);
    }

    #[test]
    fn a_saved_layout_gets_its_missing_panels_back() -> Result<()> {
        let json: &str = r#"{"placement":[["History","RightTop"]],"shown":["Files","Changes","History"]}"#;
        let layout: Layout = serde_json::from_str::<Layout>(json)?.restored();
        assert_eq!(layout.zone_of(Panel::History), Zone::RightTop);
        assert_eq!(layout.zone_of(Panel::Files), Zone::LeftTop);
        assert_eq!(layout.shown, [Panel::Changes, Panel::History]);
        Ok(())
    }

    #[test]
    fn settings_of_the_previous_version_are_still_read() -> Result<()> {
        let json: &str = r#"{"recent":["a"],"layout":{"order":["Viewer"],"open":["Viewer"],"files_width":1.0}}"#;
        let settings: Settings = serde_json::from_str(json)?;
        assert_eq!((settings.recent.len(), settings.layout), (1, Layout::default()));
        Ok(())
    }
}
