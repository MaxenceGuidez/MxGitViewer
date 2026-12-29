//! What there is to know about a file or a folder.

use super::text::{self, TextFile};
use crate::images;
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Larger files are not read to tell what they hold.
const MAX_READ: u64 = 64 * 1024 * 1024;
const PROGRESS_PERIOD: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// Encoding with its line endings, and the count of lines.
    Text(String, usize),
    /// Size in pixels.
    Image(u32, u32),
    Folder,
    Other,
}

#[derive(Clone, Debug)]
pub struct Properties {
    pub content: Content,
    /// Of a file. The one of a folder has to be added up.
    pub size: u64,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub is_read_only: bool,
    pub is_hidden: bool,
    /// Where a symbolic link goes.
    pub target: Option<PathBuf>,
}

/// Everything in a folder, at any depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Total {
    pub files: usize,
    pub folders: usize,
    pub size: u64,
}

#[cfg(windows)]
fn is_hidden(metadata: &std::fs::Metadata, _path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const HIDDEN: u32 = 0x2;
    metadata.file_attributes() & HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(_metadata: &std::fs::Metadata, path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

fn content_of(path: &Path, size: u64) -> Content {
    let Some(content) = (size <= MAX_READ).then(|| std::fs::read(path).ok()).flatten() else { return Content::Other };
    if let Some((width, height)) = images::dimensions(&content) { return Content::Image(width, height); }
    match text::parse(&content) {
        Ok(TextFile { text, format, .. }) => Content::Text(format.to_string(), text.split('\n').count()),
        Err(_) => Content::Other,
    }
}

impl Properties {
    pub fn read(path: &Path) -> Result<Self> {
        let error = || format!("Cannot read {}", path.display());
        let target: Option<PathBuf> = std::fs::read_link(path).ok();
        let metadata: std::fs::Metadata = std::fs::metadata(path).with_context(error)?;
        let content: Content = if metadata.is_dir() { Content::Folder } else { content_of(path, metadata.len()) };
        Ok(Self {
            content,
            size: metadata.len(),
            created: metadata.created().ok(),
            modified: metadata.modified().ok(),
            is_read_only: metadata.permissions().readonly() && !metadata.is_dir(),
            is_hidden: is_hidden(&metadata, path),
            target,
        })
    }
}

/// Adds up a folder. `tell` hears about the progress, and stops it by returning false.
pub fn add_up(folder: &Path, mut tell: impl FnMut(Total) -> bool) -> Total {
    let mut total: Total = Total::default();
    let mut waiting: Vec<PathBuf> = vec![folder.to_owned()];
    let mut told: Instant = Instant::now();
    while let Some(folder) = waiting.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            // links are not followed: they can lead back here
            let Ok(metadata) = entry.metadata() else { continue };
            if metadata.is_dir() {
                total.folders += 1;
                waiting.push(entry.path());
            } else {
                total.files += 1;
                total.size += metadata.len();
            }
        }
        if told.elapsed() >= PROGRESS_PERIOD {
            told = Instant::now();
            if !tell(total) { return total; }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_a_file_holds() {
        let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
        let path: PathBuf = folder.path().join("a.txt");
        std::fs::write(&path, "one\r\ntwo\r\n").unwrap();
        let properties: Properties = Properties::read(&path).unwrap();
        assert_eq!(properties.content, Content::Text("UTF-8, CRLF".into(), 3));
        assert_eq!((properties.size, properties.is_read_only), (10, false));
        std::fs::write(&path, b"\0\x01\xff").unwrap();
        assert_eq!(Properties::read(&path).unwrap().content, Content::Other);
        assert_eq!(Properties::read(folder.path()).unwrap().content, Content::Folder);
        assert!(Properties::read(&folder.path().join("missing")).is_err());
    }

    #[test]
    fn adds_up_a_folder() {
        let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("a/b")).unwrap();
        std::fs::write(folder.path().join("one"), "123").unwrap();
        std::fs::write(folder.path().join("a/b/two"), "4567").unwrap();
        assert_eq!(add_up(folder.path(), |_| true), Total { files: 2, folders: 2, size: 7 });
    }
}
