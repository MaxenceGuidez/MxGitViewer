mod cache;
pub mod blame;
pub mod cleanup;
pub mod clone;
pub mod command;
pub mod compare;
pub mod contents;
pub mod details;
pub mod diff;
pub mod draft;
pub mod explain;
pub mod files;
pub mod graph;
pub mod hosts;
pub mod identity;
pub mod ignore;
pub mod init;
pub mod line_changes;
pub mod log;
pub mod merge;
pub mod patches;
pub mod pull;
pub mod push;
pub mod refs;
pub mod remotes;
pub mod releases;
pub mod rewrite;
pub mod sent_tags;
pub mod squash;
pub mod stash;
pub mod status;
pub mod submodules;
pub mod tags;
pub mod touched;
pub mod trust;
pub mod worktrees;

pub use gix::ObjectId;

use std::path::{Path, PathBuf};

/// Folder of what the application keeps in the Git directory of a repository.
pub fn storage_in(git_dir: &Path) -> PathBuf {
    git_dir.join("mx-git-viewer")
}

/// Same ones, from the directory of the repository. Empty when there is no repository there anymore.
///
/// A linked working tree has its own next to the shared one.
pub fn storages_of(repository: &Path) -> Vec<PathBuf> {
    let Ok(repository) = gix::open(repository) else { return Vec::new() };
    let mut storages: Vec<PathBuf> = [repository.common_dir(), repository.git_dir()].map(storage_in).into();
    storages.dedup();
    storages
}
