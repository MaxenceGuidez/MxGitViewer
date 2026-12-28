use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 20;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub open: Vec<PathBuf>,
    pub active: usize,
    pub recent: Vec<PathBuf>,
    /// x, y, width, height in logical pixels.
    pub window: Option<[f32; 4]>,
    pub maximized: bool,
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
        Self::file()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default()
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
