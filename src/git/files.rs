use super::command;
use anyhow::Result;
use rustc_hash::FxHashSet;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_directory: bool,
    pub is_hidden: bool,
}

/// Lists a directory of the working tree, given with a trailing slash. The root is empty.
pub fn read_directory(workdir: &Path, directory: &str) -> Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = std::fs::read_dir(workdir.join(directory))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind: std::fs::FileType = entry.file_type().ok()?;
            let is_directory: bool = if kind.is_symlink() { entry.path().is_dir() } else { kind.is_dir() };
            let name: String = entry.file_name().to_string_lossy().into_owned();
            let is_hidden: bool = name.starts_with('.') || has_hidden_attribute(&entry);
            Some(Entry { name, is_directory, is_hidden })
        })
        .filter(|entry| entry.name != ".git")
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.is_directory, entry.name.to_lowercase()));
    Ok(entries)
}

#[cfg(windows)]
fn has_hidden_attribute(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    // already read along with the directory
    entry.metadata().is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

#[cfg(not(windows))]
fn has_hidden_attribute(_entry: &std::fs::DirEntry) -> bool {
    false
}

/// Folders can hold a whole disk.
const MAX_WALKED: usize = 100_000;

/// The root of a working tree always has one, be it a file.
fn is_repository(workdir: &Path) -> bool {
    workdir.join(".git").exists()
}

/// Files of a folder that is not a repository. Links are not followed.
fn walk(folder: &Path) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut waiting: std::collections::VecDeque<String> = [String::new()].into();
    while let Some(directory) = waiting.pop_front() {
        for entry in std::fs::read_dir(folder.join(&directory)).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path: String = format!("{directory}{}", entry.file_name().to_string_lossy());
            if kind.is_dir() {
                waiting.push_back(format!("{path}/"));
            } else {
                files.push(path);
            }
        }
        if files.len() + waiting.len() >= MAX_WALKED { break; }
    }
    files.sort_unstable();
    files
}

/// Every file of the working tree that is not ignored, sorted by path.
pub fn read_files(workdir: &Path) -> Result<Vec<String>> {
    if !is_repository(workdir) { return Ok(walk(workdir)); }
    let output: Vec<u8> =
        command::read(workdir, &["ls-files", "--cached", "--others", "--exclude-standard", "-z"])?;
    let mut files: Vec<String> =
        String::from_utf8_lossy(&output).split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect();
    files.sort_unstable();
    // a file in conflict is listed once per side
    files.dedup();
    Ok(files)
}

/// Directories leading to a path, each with a trailing slash.
pub fn directories_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..=end])
}

/// Ignored paths. A directory ignored as a whole is one entry with a trailing slash.
pub fn read_ignored(workdir: &Path) -> Result<FxHashSet<String>> {
    if !is_repository(workdir) { return Ok(FxHashSet::default()); }
    let output: Vec<u8> =
        command::read(workdir, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])?;
    Ok(String::from_utf8_lossy(&output).split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect())
}
