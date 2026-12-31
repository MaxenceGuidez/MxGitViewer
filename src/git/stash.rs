//! Changes put aside. `git stash` refuses renamed files and takes the staged ones along when it is given a few files, and
//! cannot bring back one that left the index and stayed on the disk. So stashes are written here, in the same format: Git
//! brings them back as its own.

use super::command;
use super::details::{self, CommitDetails, Renames};
use super::status::{ChangeKind, FileChange};
use anyhow::{Context as _, Result, ensure};
use gix::ObjectId;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub id: ObjectId,
    /// Name that Git gives to it for now: it changes when another one comes or goes.
    pub reference: String,
    pub message: String,
}

pub fn read_all(workdir: &Path, git_dir: &Path) -> Vec<Stash> {
    // spare a process for the common case
    let has_stash: bool = git_dir.join("refs/stash").exists() || git_dir.join("logs/refs/stash").exists();
    if !has_stash { return Vec::new(); }
    let output: Vec<u8> = command::read(workdir, &["stash", "list", "--format=%gd%x00%H%x00%s"]).unwrap_or_default();
    let stash = |line: &str| -> Option<Stash> {
        let mut fields = line.splitn(3, '\0');
        let (reference, id, message): (&str, &str, &str) = (fields.next()?, fields.next()?, fields.next()?);
        let id: ObjectId = ObjectId::from_hex(id.as_bytes()).ok()?;
        Some(Stash { id, reference: reference.to_owned(), message: message.to_owned() })
    };
    String::from_utf8_lossy(&output).lines().filter_map(stash).collect()
}

/// What a stash holds. Its new files are in a commit of their own, the third parent.
pub fn details(repo: &gix::Repository, id: ObjectId) -> Result<CommitDetails> {
    let mut details: CommitDetails = details::read(repo, id, Renames::Similar)?;
    let new_files: Option<ObjectId> = details.parents.get(2).copied();
    if let Some(new_files) = new_files {
        let added: Vec<FileChange> = details::changes_between(repo, None, new_files, Renames::Exact)?;
        details.changes.extend(added.into_iter().map(|change| FileChange { kind: ChangeKind::Untracked, ..change }));
        details.changes.sort_by(|left, right| left.path.cmp(&right.path));
    }
    details.parents.truncate(1);
    details.stash = Some(details::Stashed { new_files });
    Ok(details)
}

/// Puts these files aside, and leaves the other ones alone.
pub fn push(workdir: &Path, changes: &[FileChange], message: &str) -> Result<()> {
    let is_on_disk = |change: &&FileChange| workdir.join(&change.path).symlink_metadata().is_ok();
    let (new, tracked): (Vec<&FileChange>, Vec<&FileChange>) =
        changes.iter().partition(|change| change.kind == ChangeKind::Untracked);
    // Git stops following the ones that are still there: they stay
    let (unfollowed, tracked): (Vec<&FileChange>, Vec<&FileChange>) =
        tracked.into_iter().partition(|change| change.kind == ChangeKind::Deleted && is_on_disk(change));
    let paths = |changes: &[&FileChange]| -> Vec<String> { changes.iter().map(|change| change.path.clone()).collect() };
    let both_sides: Vec<String> = tracked.iter().flat_map(|change| change.all_paths()).cloned().collect();

    let run = |args: &[&str]| command::run(workdir, args);
    let head: String = run(&["rev-parse", "--verify", "HEAD"]).ok().context("Commit something before you stash changes")?;
    let branch: String = run(&["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch: &str = if branch == "HEAD" { "(no branch)" } else { &branch };
    let title: String = match message {
        "" => format!("WIP on {branch}: {}", run(&["log", "-1", "--format=%h %s"])?),
        _ => format!("On {branch}: {message}"),
    };
    let committed: String = run(&["rev-parse", "HEAD^{tree}"])?;
    let index: String = run(&["commit-tree", &committed, "-p", &head, "-m", &format!("index on {branch}")])?;
    let tree: String = command::tree_with(workdir, true, &both_sides, &paths(&unfollowed))?;
    let mut args: Vec<String> = ["commit-tree", &tree, "-p", &head, "-p", &index].map(str::to_owned).into();
    if !new.is_empty() {
        let tree: String = command::tree_with(workdir, false, &paths(&new), &[])?;
        let files: String = run(&["commit-tree", &tree, "-m", &format!("untracked files on {branch}")])?;
        args.extend(["-p".to_owned(), files]);
    }
    args.extend(["-m".to_owned(), title.clone()]);
    let stash: String = run(&args.iter().map(String::as_str).collect::<Vec<&str>>())?;
    ensure!(!stash.is_empty(), "Git did not write this stash");
    run(&["stash", "store", "--quiet", "-m", &title, &stash])?;

    // everything is safe in the stash from here
    let of = |kinds: &[ChangeKind]| -> Vec<String> {
        tracked.iter().filter(|change| kinds.contains(&change.kind)).map(|change| change.path.clone()).collect()
    };
    let added: Vec<String> = of(&[ChangeKind::Added, ChangeKind::Renamed]);
    let mut restored: Vec<String> = of(&[ChangeKind::Modified, ChangeKind::Deleted, ChangeKind::Conflicted]);
    restored.extend(tracked.iter().filter_map(|change| change.old_path.clone()));
    command::run_on_paths(workdir, &["rm", "--cached", "--quiet", "--force", "--ignore-unmatch"], &added)?;
    command::run_on_paths(workdir, &["restore", "--source=HEAD", "--staged", "--worktree"], &restored)?;
    command::run_on_paths(workdir, &["restore", "--source=HEAD", "--staged"], &paths(&unfollowed))?;
    for path in added.iter().chain(&paths(&new)) {
        remove(workdir, path)?;
    }
    Ok(())
}

/// Deletes a file, with the folders that it leaves empty.
fn remove(workdir: &Path, path: &str) -> Result<()> {
    let file: std::path::PathBuf = workdir.join(path);
    if file.symlink_metadata().is_err() { return Ok(()); }
    std::fs::remove_file(&file).with_context(|| format!("Cannot delete {path}"))?;
    let folders = file.ancestors().skip(1).take_while(|folder| *folder != workdir);
    // it fails on the first one that is not empty
    let _ = folders.map(std::fs::remove_dir).take_while(std::io::Result::is_ok).count();
    Ok(())
}
