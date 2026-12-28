mod cache;
pub mod clone;
pub mod command;
pub mod details;
pub mod diff;
pub mod files;
pub mod graph;
pub mod log;
pub mod refs;
pub mod releases;
pub mod status;

pub use gix::ObjectId;

use std::path::{Path, PathBuf};

/// Folder of what the application keeps in the Git directory of a repository.
pub fn storage_in(git_dir: &Path) -> PathBuf {
    git_dir.join("mx-git-viewer")
}

/// Same one, from the directory of the repository. None when there is no repository there anymore.
pub fn storage_of(repository: &Path) -> Option<PathBuf> {
    Some(storage_in(gix::open(repository).ok()?.common_dir()))
}
