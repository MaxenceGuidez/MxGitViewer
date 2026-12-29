//! What is in progress in a repository: a merge, a rebase and the like, with the ways out of it.

use super::model::{Document, ModelEvent, RepoModel};
use super::prompt::{self, Prompt};
use gpui::{App, Entity, Window};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::refs::Head;
use mx_git_viewer::git::status::{ChangeKind, FileChange, Operation, Status};

pub const HAS_CONFLICTS: &str = "Resolve the conflicts first";

pub fn conflicts(status: &Status) -> impl Iterator<Item = &FileChange> {
    status.changes.iter().filter(|change| change.kind == ChangeKind::Conflicted)
}

pub fn has_conflicts(status: &Status) -> bool {
    conflicts(status).next().is_some()
}

/// Current branch, with what happens to it.
pub fn branch_label(model: &RepoModel) -> String {
    let branch: &str = match (&model.snapshot.refs.head, &model.status.rebased) {
        (_, Some(branch)) => branch,
        (Head::Unknown, None) => "",
        (Head::Branch(name), None) => name,
        (Head::Detached(_), None) => "detached",
    };
    match model.status.operation {
        Some(Operation::Merge) => format!("Merging into {branch}"),
        Some(Operation::Rebase) => format!("Rebasing {branch}"),
        Some(Operation::CherryPick) => format!("Cherry-picking to {branch}"),
        Some(Operation::Revert) => format!("Reverting in {branch}"),
        None => branch.to_owned(),
    }
}

/// Opens the first file in conflict.
pub fn resolve(model: &Entity<RepoModel>, cx: &mut App) {
    model.update(cx, |model, cx| {
        let Some(change) = conflicts(&model.status).next().cloned() else { return };
        cx.emit(ModelEvent::Open(Document::Diff { source: DiffSource::Worktree, change }));
    });
}

pub fn proceed(model: &Entity<RepoModel>, operation: Operation, cx: &mut App) {
    model.update(cx, |model, cx| model.git("Working…", &[operation.command(), "--continue"], cx));
}

/// Asks before the answers already given to the conflicts are lost.
pub fn ask_abort(model: &Entity<RepoModel>, operation: Operation, window: &mut Window, cx: &mut App) {
    let name: String = operation.name().to_lowercase();
    let prompt: Prompt = Prompt::new(format!("Abort the {name}?"), "Abort")
        .message(format!(
            "The branch and its files go back to what they were before the {name}. Conflicts that you already resolved are lost.",
        ))
        .danger();
    let model: Entity<RepoModel> = model.clone();
    prompt::open(prompt, window, cx, move |_, _, cx| {
        model.update(cx, |model, cx| model.git("Aborting…", &[operation.command(), "--abort"], cx));
    });
}
