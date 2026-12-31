use crate::language::Language;
use crate::logs::Noted as _;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MAX_KNOWN: usize = 200;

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

/// Colors of the interface. Each one has the name of a mineral, in a single word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    #[serde(alias = "Dark", alias = "System")]
    Graphite,
    Onyx,
    Silex,
    Lapis,
    Cobalt,
    Tanzanite,
    Agate,
    Tourmaline,
    Vanadinite,
    Pyrite,
    Olivine,
    Malachite,
    Turquoise,
    Fluorite,
    #[serde(alias = "Light")]
    Quartz,
    Talc,
    Citrine,
    Mica,
    Morganite,
    Kunzite,
    Larimar,
    Jade,
}

impl Theme {
    /// In the order of the settings.
    pub const ALL: [Self; 22] = [
        Self::Graphite, Self::Onyx, Self::Silex, Self::Lapis, Self::Cobalt, Self::Tanzanite, Self::Agate,
        Self::Tourmaline, Self::Vanadinite, Self::Pyrite, Self::Olivine, Self::Malachite, Self::Turquoise,
        Self::Fluorite, Self::Quartz, Self::Talc, Self::Citrine, Self::Mica, Self::Morganite, Self::Kunzite,
        Self::Larimar, Self::Jade,
    ];

    /// The same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Onyx => "Onyx",
            Self::Silex => "Silex",
            Self::Lapis => "Lapis",
            Self::Cobalt => "Cobalt",
            Self::Tanzanite => "Tanzanite",
            Self::Agate => "Agate",
            Self::Tourmaline => "Tourmaline",
            Self::Vanadinite => "Vanadinite",
            Self::Pyrite => "Pyrite",
            Self::Olivine => "Olivine",
            Self::Malachite => "Malachite",
            Self::Turquoise => "Turquoise",
            Self::Fluorite => "Fluorite",
            Self::Quartz => "Quartz",
            Self::Talc => "Talc",
            Self::Citrine => "Citrine",
            Self::Mica => "Mica",
            Self::Morganite => "Morganite",
            Self::Kunzite => "Kunzite",
            Self::Larimar => "Larimar",
            Self::Jade => "Jade",
        }
    }
}

/// How a file in conflict is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictView {
    /// Yours, the result and theirs side by side.
    #[default]
    Panes,
    /// The file as Git wrote it, with its markers.
    Markers,
}

/// Choices of the settings about the look of the application, whatever the repository.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// English for the ones who never chose, except the very first time: it is then the one of Windows.
    pub language: Language,
    pub theme: Theme,
    #[serde(alias = "project_switcher")]
    pub repository_switcher: RepositorySwitcher,
    pub actions_place: ActionsPlace,
    /// Every repository keeps an arrangement of its own.
    pub has_own_layouts: bool,
    #[serde(alias = "is_simple", deserialize_with = "read_interface")]
    pub interface: Interface,
    pub conflicts: ConflictView,
    pub animations: Animations,
    pub title_bar: TitleBarPress,
    pub logs: LogsLife,
    pub copy_names: CopyNames,
    pub scale: Scale,
    pub pull: PullMode,
    /// Diffs show lines whose spaces changed as if nothing did.
    pub ignores_spaces: bool,
    /// Files that Git ignores are there too when one is looked for by its name.
    pub finds_ignored: bool,
    /// Same for a text in every file.
    pub searches_ignored: bool,
}

impl Appearance {
    /// Everything as at first, but what users read the settings with, and how much they see of the application.
    pub fn reset(self) -> Self {
        Self { language: self.language, interface: self.interface, ..Self::default() }
    }
}

/// What is added to the name of a copy when the one of the original is taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CopyNames {
    #[default]
    Parentheses,
    TightParentheses,
    Brackets,
    Space,
    SpacedDash,
    Dash,
    Underscore,
    TwoDigits,
    Dot,
    /// The one of the Explorer.
    Word,
    DashWord,
    UnderscoreWord,
}

impl CopyNames {
    /// In the order of the settings.
    pub const ALL: [Self; 12] = [
        Self::Parentheses, Self::TightParentheses, Self::Brackets, Self::Space, Self::SpacedDash, Self::Dash,
        Self::Underscore, Self::TwoDigits, Self::Dot, Self::Word, Self::DashWord, Self::UnderscoreWord,
    ];

    /// End of the name of a copy, before its extension. The first one is 1.
    pub fn suffix(self, rank: u32) -> String {
        match self {
            Self::Parentheses => format!(" ({rank})"),
            Self::TightParentheses => format!("({rank})"),
            Self::Brackets => format!(" [{rank}]"),
            Self::Space => format!(" {rank}"),
            Self::SpacedDash => format!(" - {rank}"),
            Self::Dash => format!("-{rank}"),
            Self::Underscore => format!("_{rank}"),
            Self::TwoDigits => format!("_{rank:02}"),
            Self::Dot => format!(".{rank}"),
            Self::Word if rank == 1 => " - Copy".to_owned(),
            Self::Word => format!(" - Copy ({rank})"),
            Self::DashWord if rank == 1 => "-copy".to_owned(),
            Self::DashWord => format!("-copy-{rank}"),
            Self::UnderscoreWord if rank == 1 => "_copy".to_owned(),
            Self::UnderscoreWord => format!("_copy_{rank}"),
        }
    }
}

/// Size of the interface, in percent of the one that Windows asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "u16")]
pub struct Scale(u16);

impl Default for Scale {
    fn default() -> Self {
        Self(100)
    }
}

impl From<u16> for Scale {
    /// The closest one that can be chosen.
    fn from(percent: u16) -> Self {
        Self::ALL.into_iter().min_by_key(|scale| scale.0.abs_diff(percent)).unwrap_or_default()
    }
}

impl Scale {
    /// The panels do not fit in a small screen beyond these.
    pub const ALL: [Self; 8] = [Self(80), Self(90), Self(100), Self(110), Self(120), Self(130), Self(140), Self(150)];

    pub fn percent(self) -> u16 {
        self.0
    }

    /// Next one, larger or smaller, or itself at the end.
    pub fn step(self, is_larger: bool) -> Self {
        let place: usize = Self::ALL.iter().position(|scale| *scale == self).unwrap_or(2);
        let place: usize = if is_larger { place + 1 } else { place.saturating_sub(1) };
        Self::ALL[place.min(Self::ALL.len() - 1)]
    }
}

/// How a pull joins commits made on both sides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PullMode {
    /// As the settings of Git say, which is a merge when they say nothing.
    #[default]
    Git,
    Merge,
    Rebase,
}

/// How long the logs of a day are kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogsLife {
    Week,
    #[default]
    Month,
    Quarter,
    Year,
}

impl LogsLife {
    pub fn days(self) -> u16 {
        match self {
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
            Self::Year => 365,
        }
    }
}

/// Whether the interface moves. Windows can also ask for no animation at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Animations {
    #[default]
    On,
    Off,
}

/// What a click on the title bar does while a dialog is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleBarPress {
    #[default]
    ClosesDialog,
    MovesWindow,
}

/// How many options the interface has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interface {
    /// Only what it takes to commit, pull, push and look at changes.
    Simple,
    #[default]
    Complete,
    /// Also what rewrites the commits that others may have.
    Expert,
}

/// It was only simple or not until 0.18.
fn read_interface<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Interface, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        IsSimple(bool),
        Interface(Interface),
    }
    Ok(match Saved::deserialize(deserializer)? {
        Saved::IsSimple(true) => Interface::Simple,
        Saved::IsSimple(false) => Interface::Complete,
        Saved::Interface(interface) => interface,
    })
}

/// Part of the list of branches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BranchSection {
    Local,
    Remote,
    Stashes,
    Tags,
}

impl BranchSection {
    pub const ALL: [Self; 4] = [Self::Local, Self::Remote, Self::Stashes, Self::Tags];
}

/// Arrangement of the panels.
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
    /// Part of the height given to it when it is under them.
    pub message_height_share: f32,
    /// Part of the height of the details given to the message of a commit.
    pub information_share: f32,
    pub has_branches: bool,
    /// Every one of them, from the top.
    pub branch_sections: Vec<BranchSection>,
    pub has_hidden_files: bool,
    /// Same choice for the simple interface.
    pub has_hidden_files_when_simple: bool,
    pub is_files_flat: bool,
    pub is_changes_flat: bool,
    pub is_details_flat: bool,
    pub is_picker_flat: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            placement: vec![
                (Panel::Files, Zone::LeftTop),
                (Panel::Changes, Zone::LeftTop),
                (Panel::History, Zone::LeftBottom),
            ],
            shown: vec![Panel::Files],
            left_width: 350.,
            right_width: 350.,
            bottom_share: 0.45,
            branches_width: 210.,
            details_width: 290.,
            branches_share: 0.25,
            details_share: 0.35,
            message_share: 0.38,
            message_height_share: 0.36,
            information_share: 0.38,
            has_branches: true,
            branch_sections: BranchSection::ALL.into(),
            has_hidden_files: true,
            has_hidden_files_when_simple: false,
            is_files_flat: false,
            is_changes_flat: false,
            is_details_flat: false,
            is_picker_flat: false,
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

    /// Gives a section the place of another one, which makes room for it.
    pub fn move_section(&mut self, moved: BranchSection, target: BranchSection) {
        let position = |section: BranchSection| self.branch_sections.iter().position(|other| *other == section);
        let (Some(from), Some(to)) = (position(moved), position(target)) else { return };
        self.branch_sections.remove(from);
        self.branch_sections.insert(to, moved);
    }

    /// What the simple interface shows of it: panels keep their place and size, and lose most of their options.
    pub fn simplified(&self) -> Self {
        Self {
            has_branches: false,
            has_hidden_files: self.has_hidden_files_when_simple,
            is_files_flat: false,
            is_changes_flat: false,
            is_details_flat: false,
            is_picker_flat: false,
            ..self.clone()
        }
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
        let mut sections: Vec<BranchSection> = Vec::with_capacity(BranchSection::ALL.len());
        for section in self.branch_sections.drain(..).chain(BranchSection::ALL) {
            if !sections.contains(&section) {
                sections.push(section);
            }
        }
        self.branch_sections = sections;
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
    /// Repositories opened before, last one first. Only used to find what to erase, and where to clone.
    #[serde(alias = "recent")]
    pub known: Vec<PathBuf>,
    /// x, y, width, height in logical pixels.
    pub window: Option<[f32; 4]>,
    pub maximized: bool,
    pub appearance: Appearance,
    /// The one of every repository, unless they have their own.
    pub layout: Layout,
    pub layouts: BTreeMap<PathBuf, Layout>,
    /// Repositories allowed to start programs.
    pub trusted: Vec<PathBuf>,
    /// Shortcuts of the keyboard that the user turned off.
    pub disabled_shortcuts: BTreeSet<String>,
    /// Keys of the ones that the user gave others to.
    pub shortcuts: BTreeMap<String, String>,
    /// The first question was answered.
    pub is_welcomed: bool,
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

    /// One file per day of everything that happened, for a while.
    pub fn logs() -> Option<PathBuf> {
        Some(Self::directory()?.join("logs"))
    }

    /// Where versions of files wait for the application they are dragged to.
    pub fn dragged_files() -> Option<PathBuf> {
        Some(Self::directory()?.join("dragged"))
    }

    pub fn load() -> Self {
        Self::file()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|json| Self::parse(&json).noted("The settings cannot be read, and start over").ok())
            .unwrap_or_else(Self::first)
    }

    /// The ones of somebody who opens the application for the first time.
    pub fn first() -> Self {
        let appearance: Appearance = Appearance { language: Language::of_system(), ..Appearance::default() };
        Self { appearance, ..Self::default() }
    }

    fn parse(json: &[u8]) -> Result<Self> {
        let mut json: serde_json::Value = serde_json::from_slice(json)?;
        if json.get("appearance").is_none() && let Some(layout) = json.get("layout").cloned() {
            // where it was in the previous versions
            json["appearance"] = layout;
        }
        if json.get("trusted").is_none() && let Some(known) = json.get("known").or_else(|| json.get("recent")).cloned() {
            // they were all opened before anything was asked
            json["trusted"] = known;
        }
        if json.get("is_welcomed").is_none() {
            // these settings are older than the question
            json["is_welcomed"] = true.into();
        }
        let settings: Self = serde_json::from_value(json)?;
        let layouts: BTreeMap<PathBuf, Layout> =
            settings.layouts.into_iter().map(|(path, layout)| (path, layout.restored())).collect();
        Ok(Self { layout: settings.layout.restored(), layouts, ..settings })
    }

    /// Repository on screen when the application starts without being asked for one.
    pub fn first_open(&self) -> Option<&PathBuf> {
        let open: Vec<&PathBuf> = self.open.iter().filter(|path| path.exists()).collect();
        open.get(self.active.min(open.len().saturating_sub(1))).copied()
    }

    /// Arrangement a repository opens with.
    pub fn layout_of(&self, repository: &Path) -> Layout {
        match self.appearance.has_own_layouts {
            true => self.layouts.get(repository).cloned().unwrap_or_default(),
            false => self.layout.clone(),
        }
    }

    pub fn keep_layout(&mut self, repository: Option<&Path>, layout: &Layout) {
        match repository {
            Some(repository) if self.appearance.has_own_layouts => {
                self.layouts.insert(repository.to_owned(), layout.clone());
            }
            _ => self.layout = layout.clone(),
        }
    }

    /// Repositories start from the arrangement they were sharing, or share the one on screen.
    pub fn set_appearance(&mut self, appearance: Appearance, layout: &Layout) {
        if appearance.has_own_layouts != self.appearance.has_own_layouts {
            let owners: &[PathBuf] = if appearance.has_own_layouts { &self.open } else { &[] };
            self.layouts = owners.iter().map(|path| (path.clone(), layout.clone())).collect();
            self.layout = layout.clone();
        }
        self.appearance = appearance;
    }

    pub fn save(&self) -> Result<()> {
        let Some(file) = Self::file() else { return Ok(()) };
        crate::changelists::write_atomically(&file, &serde_json::to_vec_pretty(self)?).noted("Cannot save the settings")
    }

    /// Deletes everything stored for the user, and what was stored in the Git directory of known repositories.
    pub fn erase(repositories: &[PathBuf]) -> Result<()> {
        let stored = repositories.iter().flat_map(|repository| crate::git::storages_of(repository));
        for directory in stored.chain(Self::directory()) {
            // the logs are in there
            match crate::logs::hold(|| std::fs::remove_dir_all(&directory)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error).with_context(|| format!("Cannot delete {}", directory.display()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn trust(&mut self, path: &Path) {
        if !self.trusted.iter().any(|trusted| trusted == path) {
            self.trusted.push(path.to_owned());
        }
        crate::git::trust::trust([path.to_owned()]);
    }

    pub fn remember(&mut self, path: &Path) {
        self.known.retain(|known| known != path);
        self.known.insert(0, path.to_owned());
        self.known.truncate(MAX_KNOWN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_shows_one_panel_at_a_time() {
        let mut layout: Layout = Layout::default();
        layout.set_open(Panel::Changes, true);
        layout.set_open(Panel::History, true);
        assert_eq!(layout.shown, [Panel::Changes, Panel::History]);
        layout.set_open(Panel::Files, true);
        assert_eq!(layout.shown, [Panel::History, Panel::Files]);
        layout.move_panel(Panel::Files, Zone::LeftBottom, None);
        assert_eq!((layout.shown_in(Zone::LeftTop), layout.shown_in(Zone::LeftBottom)), (None, Some(Panel::Files)));
        layout.move_panel(Panel::Changes, Zone::LeftBottom, None);
        assert_eq!(layout.shown, [Panel::Files]);
    }

    #[test]
    fn buttons_go_where_they_are_dropped() {
        let mut layout: Layout = Layout { shown: vec![Panel::Changes, Panel::History], ..Layout::default() };
        layout.move_panel(Panel::Files, Zone::LeftTop, Some(Panel::Changes));
        assert_eq!(layout.panels_in(Zone::LeftTop).collect::<Vec<Panel>>(), [Panel::Changes, Panel::Files]);
        layout.move_panel(Panel::Files, Zone::LeftTop, Some(Panel::Changes));
        assert_eq!(layout.panels_in(Zone::LeftTop).collect::<Vec<Panel>>(), [Panel::Files, Panel::Changes]);
        layout.move_panel(Panel::History, Zone::LeftTop, Some(Panel::Changes));
        assert_eq!(layout.panels_in(Zone::LeftTop).collect::<Vec<Panel>>(), [Panel::Files, Panel::History, Panel::Changes]);
        assert_eq!(layout.shown, [Panel::History]);
    }

    #[test]
    fn sections_of_the_branches_go_where_they_are_dropped() -> Result<()> {
        use BranchSection::{Local, Remote, Stashes, Tags};
        let mut layout: Layout = Layout::default();
        layout.move_section(Tags, Local);
        assert_eq!(layout.branch_sections, [Tags, Local, Remote, Stashes]);
        layout.move_section(Tags, Remote);
        assert_eq!(layout.branch_sections, [Local, Remote, Tags, Stashes]);
        layout.move_section(Remote, Remote);
        assert_eq!(layout.branch_sections, [Local, Remote, Tags, Stashes]);
        let json: &str = r#"{"branch_sections":["Tags","Local","Tags"]}"#;
        assert_eq!(serde_json::from_str::<Layout>(json)?.restored().branch_sections, [Tags, Local, Remote, Stashes]);
        Ok(())
    }

    #[test]
    fn a_reset_keeps_the_language_and_the_interface() {
        let chosen: Appearance = Appearance {
            language: Language::French,
            interface: Interface::Expert,
            copy_names: CopyNames::Dash,
            ..Appearance::default()
        };
        let expected: Appearance =
            Appearance { language: Language::French, interface: Interface::Expert, ..Appearance::default() };
        assert_eq!(chosen.reset(), expected);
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
        let settings: Settings = Settings::parse(json.as_bytes())?;
        assert_eq!((settings.known.len(), settings.trusted.len(), settings.layout), (1, 1, Layout::default()));
        assert!(settings.is_welcomed && !Settings::default().is_welcomed);
        let json: &str = r#"{"layout":{"repository_switcher":"Menu","actions_place":"Right","left_width":300.0}}"#;
        let settings: Settings = Settings::parse(json.as_bytes())?;
        assert_eq!(settings.appearance.repository_switcher, RepositorySwitcher::Menu);
        assert_eq!((settings.appearance.actions_place, settings.layout.left_width), (ActionsPlace::Right, 300.));
        Ok(())
    }

    #[test]
    fn the_simple_interface_only_hides_options() {
        let chosen: Layout = Layout { is_changes_flat: true, left_width: 300., ..Layout::default() };
        let expected: Layout =
            Layout { left_width: 300., has_branches: false, has_hidden_files: false, ..Layout::default() };
        assert_eq!(chosen.simplified(), expected);
        let chosen: Layout = Layout { has_hidden_files: false, has_hidden_files_when_simple: true, ..chosen };
        assert!(chosen.simplified().has_hidden_files);
    }

    #[test]
    fn the_interface_is_found_in_older_settings() {
        let read = |text: &str| serde_json::from_str::<Appearance>(text).unwrap().interface;
        assert_eq!(read(r#"{"is_simple":true}"#), Interface::Simple);
        assert_eq!(read(r#"{"is_simple":false}"#), Interface::Complete);
        assert_eq!(read("{}"), Interface::Complete);
        assert_eq!(serde_json::from_str::<Appearance>("{}").unwrap().language, Language::English);
        assert_eq!(serde_json::from_str::<Appearance>("{}").unwrap().animations, Animations::On);
        assert_eq!(serde_json::from_str::<Appearance>("{}").unwrap().title_bar, TitleBarPress::ClosesDialog);
        let expert: Appearance = Appearance { interface: Interface::Expert, ..Appearance::default() };
        assert_eq!(read(&serde_json::to_string(&expert).unwrap()), Interface::Expert);
    }

    #[test]
    fn repositories_can_have_their_own_layout() -> Result<()> {
        let (first, second, new): (&Path, &Path, &Path) = (Path::new("first"), Path::new("second"), Path::new("new"));
        let mut settings: Settings = Settings { open: vec![first.into(), second.into()], ..Settings::default() };
        let shared: Layout = Layout { left_width: 300., ..Layout::default() };
        settings.keep_layout(Some(first), &shared);
        assert_eq!(settings.layout_of(new), shared);

        settings.set_appearance(Appearance { has_own_layouts: true, ..Appearance::default() }, &shared);
        let own: Layout = Layout { left_width: 500., ..Layout::default() };
        settings.keep_layout(Some(first), &own);
        let settings: Settings = Settings::parse(&serde_json::to_vec(&settings)?)?;
        assert_eq!([first, second, new].map(|path| settings.layout_of(path).left_width), [500., 300., 350.]);

        let mut settings: Settings = settings;
        settings.set_appearance(Appearance::default(), &own);
        assert_eq!((settings.layout_of(second), settings.layouts.len()), (own, 0));
        Ok(())
    }
}
