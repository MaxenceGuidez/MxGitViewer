use super::command;
use anyhow::Result;
use rustc_hash::FxHashSet;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_directory: bool,
}

/// Lists a directory of the working tree, given with a trailing slash. The root is empty.
pub fn read_directory(workdir: &Path, directory: &str) -> Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = std::fs::read_dir(workdir.join(directory))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind: std::fs::FileType = entry.file_type().ok()?;
            let is_directory: bool = if kind.is_symlink() { entry.path().is_dir() } else { kind.is_dir() };
            Some(Entry { name: entry.file_name().to_string_lossy().into_owned(), is_directory })
        })
        .filter(|entry| entry.name != ".git")
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.is_directory, entry.name.to_lowercase()));
    Ok(entries)
}

/// Every file of the working tree that is not ignored, sorted by path.
pub fn read_files(workdir: &Path) -> Result<Vec<String>> {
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
    let output: Vec<u8> =
        command::read(workdir, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])?;
    Ok(String::from_utf8_lossy(&output).split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect())
}
