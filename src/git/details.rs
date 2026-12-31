use super::status::{ChangeKind, FileChange};
use super::submodules::SubmoduleChange;
use anyhow::{Context as _, Result};
use gix::ObjectId;
use gix::object::tree::diff::ChangeDetached;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub email: String,
    pub time: i64,
}

#[derive(Clone, Debug)]
pub struct CommitDetails {
    pub id: ObjectId,
    pub message: String,
    pub author: Person,
    pub committer: Person,
    pub parents: Vec<ObjectId>,
    /// Changes against the first parent.
    pub changes: Vec<FileChange>,
    /// Set when it is not a commit of the history, but changes put aside.
    pub stash: Option<Stashed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stashed {
    /// Commit with the files that Git did not follow.
    pub new_files: Option<ObjectId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renames {
    /// Only files moved without any edit: instant on any commit.
    Exact,
    /// Also compares contents, which can be slow on huge commits.
    Similar,
}

impl CommitDetails {
    /// Whether comparing contents could still pair files up.
    pub fn may_hide_renames(&self) -> bool {
        let has = |kind: ChangeKind| self.changes.iter().any(|change| change.kind == kind);
        has(ChangeKind::Added) && has(ChangeKind::Deleted)
    }
}

pub fn read(repo: &gix::Repository, id: ObjectId, renames: Renames) -> Result<CommitDetails> {
    let commit: gix::Commit<'_> = repo.find_commit(id)?;
    let parents: Vec<ObjectId> = commit.parent_ids().map(|parent| parent.detach()).collect();
    let changes: Vec<FileChange> = changes_between(repo, parents.first().copied(), id, renames)?;
    let raw = commit.decode().context("Cannot decode commit")?;
    let person = |signature: gix::actor::SignatureRef<'_>| -> Person {
        Person {
            name: signature.name.to_string(),
            email: signature.email.to_string(),
            time: signature.seconds(),
        }
    };
    Ok(CommitDetails {
        id,
        message: raw.message.to_string().trim().to_owned(),
        author: person(raw.author()?.trim()),
        committer: person(raw.committer()?.trim()),
        parents,
        changes,
        stash: None,
    })
}

/// Files that differ from one commit to another, sorted by path.
pub fn changes_between(
    repo: &gix::Repository,
    parent: Option<ObjectId>,
    id: ObjectId,
    renames: Renames,
) -> Result<Vec<FileChange>> {
    let tree: gix::Tree<'_> = repo.find_commit(id)?.tree()?;
    // a shallow clone names parents it does not hold
    let parent_tree: Option<gix::Tree<'_>> = match parent {
        Some(parent) => repo.find_commit(parent).ok().map(|parent| parent.tree()).transpose()?,
        None => None,
    };
    let mut options: gix::diff::Options = gix::diff::Options::default();
    options.track_rewrites(Some(gix::diff::Rewrites {
        percentage: (renames == Renames::Similar).then_some(0.5),
        ..gix::diff::Rewrites::default()
    }));
    let mut changes: Vec<FileChange> = repo
        .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), options)?
        .into_iter()
        .filter_map(file_change)
        .collect();
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(changes)
}

fn file_change(change: ChangeDetached) -> Option<FileChange> {
    let (path, old_path, kind, mode) = match change {
        ChangeDetached::Addition { location, entry_mode, .. } => (location, None, ChangeKind::Added, entry_mode),
        ChangeDetached::Deletion { location, entry_mode, .. } => (location, None, ChangeKind::Deleted, entry_mode),
        ChangeDetached::Modification { location, entry_mode, .. } => (location, None, ChangeKind::Modified, entry_mode),
        ChangeDetached::Rewrite { source_location, location, entry_mode, copy, .. } => {
            let kind: ChangeKind = if copy { ChangeKind::Added } else { ChangeKind::Renamed };
            (location, Some(source_location), kind, entry_mode)
        }
    };
    if mode.is_tree() { return None; }
    let submodule: Option<SubmoduleChange> =
        mode.is_commit().then_some(SubmoduleChange { is_moved: true, is_dirty: false });
    Some(FileChange {
        path: path.to_string(),
        old_path: old_path.filter(|_| kind == ChangeKind::Renamed).map(|path| path.to_string()),
        kind,
        submodule,
    })
}
