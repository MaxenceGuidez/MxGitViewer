//! Other folders of the same repository, each one with its own branch.

use super::command;
use super::refs::{RefKind, Refs};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// `None` on a commit without any branch.
    pub branch: Option<String>,
    /// The folder that has the repository itself.
    pub is_main: bool,
    pub is_current: bool,
    /// Its folder went away without Git.
    pub is_missing: bool,
}

/// Every worktree, the main one first. Empty when there is no other one.
pub fn read(workdir: &Path, common_dir: &Path) -> Vec<Worktree> {
    // spares a process for the common case
    let has_some: bool = std::fs::read_dir(common_dir.join("worktrees")).is_ok_and(|mut entries| entries.next().is_some());
    if !has_some { return Vec::new(); }
    let output: Vec<u8> = command::read(workdir, &["worktree", "list", "--porcelain", "-z"]).unwrap_or_default();
    let worktrees: Vec<Worktree> = parse(&String::from_utf8_lossy(&output), workdir);
    if worktrees.len() > 1 { worktrees } else { Vec::new() }
}

fn parse(output: &str, workdir: &Path) -> Vec<Worktree> {
    let mut worktrees: Vec<Worktree> = Vec::new();
    for line in output.split('\0') {
        let (word, value): (&str, &str) = line.split_once(' ').unwrap_or((line, ""));
        if word == "worktree" {
            let path: PathBuf = Path::new(value).components().collect();
            let is_current: bool = is_same(&path, workdir);
            let is_main: bool = worktrees.is_empty();
            worktrees.push(Worktree { path, branch: None, is_main, is_current, is_missing: false });
            continue;
        }
        let Some(worktree) = worktrees.last_mut() else { continue };
        match word {
            "branch" => worktree.branch = Some(value.trim_start_matches("refs/heads/").to_owned()),
            "prunable" => worktree.is_missing = true,
            _ => {}
        }
    }
    worktrees
}

fn is_same(left: &Path, right: &Path) -> bool {
    let is_alike: bool = left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase();
    // Windows has two names for a folder, as RUNNER~1
    is_alike || left.canonicalize().is_ok_and(|left| right.canonicalize().is_ok_and(|right| left == right))
}

/// Folder to suggest for a branch, beside the repository.
pub fn suggested_path(repository: &Path, branch: &str) -> PathBuf {
    let name: String = repository.file_name().unwrap_or_default().to_string_lossy().into_owned();
    repository.with_file_name(format!("{name}-{}", branch.replace(['/', '\\'], "-")))
}

/// Whether a worktree can go there.
pub fn check_folder(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Give the whole path of the folder");
    let is_free: bool = std::fs::read_dir(path).map_or(!path.exists(), |mut entries| entries.next().is_none());
    ensure!(is_free, "This folder already has files in it");
    Ok(())
}

/// Checks a branch out in another folder. One of a server goes through its local one, made when it is missing.
pub fn add(workdir: &Path, refs: &Refs, kind: RefKind, name: &str, path: &Path) -> Result<()> {
    check_folder(path)?;
    let folder: String = path.to_string_lossy().into_owned();
    let local: Option<&str> = refs.split_remote(name).map(|(_, local)| local).filter(|_| kind == RefKind::Remote);
    let args: Vec<&str> = match local {
        Some(local) if refs.find(RefKind::Local, local).is_none() => vec!["--track", "-b", local, &folder, name],
        Some(local) => vec![&folder, local],
        None => vec![&folder, name],
    };
    command::run(workdir, &[&["worktree", "add"], args.as_slice()].concat()).map(drop)
}

/// Deletes the folder of a worktree. Git refuses when something in it is not committed.
pub fn remove(workdir: &Path, path: &Path) -> Result<()> {
    command::run(workdir, &["worktree", "remove", &path.to_string_lossy()]).map(drop)
}
