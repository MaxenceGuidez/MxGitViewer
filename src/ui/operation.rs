//! What is in progress in a repository: a merge, a rebase and the like, with the ways out of it.

use super::inclusion::Inclusion;
use super::model::{Document, ModelEvent, RepoModel};
use super::prompt::{self, Prompt};
use gpui::{App, Entity, Window};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::refs::Head;
use mx_git_viewer::git::rewrite;
use mx_git_viewer::git::status::{ChangeKind, FileChange, Operation, Status};
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;

pub const HAS_CONFLICTS: &str = later("Resolve the conflicts first");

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
        Some(Operation::Merge) => text!("Merging into {branch}", branch),
        Some(Operation::Rebase) => text!("Rebasing {branch}", branch),
        Some(Operation::CherryPick) => text!("Cherry-picking to {branch}", branch),
        Some(Operation::Revert) => text!("Reverting in {branch}", branch),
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
    model.update(cx, |model, cx| {
        if !model.status.is_editing { return model.git(later("Working…"), &[operation.command(), "--continue"], cx); }
        // the checked ones, as in any commit
        let added: Vec<String> = model
            .status
            .changes
            .iter()
            .filter(|change| change.kind == ChangeKind::Untracked && *model.inclusion(&change.path) != Inclusion::None)
            .map(|change| change.path.clone())
            .collect();
        model.execute(later("Rebasing…"), None, move |workdir| rewrite::proceed_edited(workdir, &added), cx).detach();
    });
}

/// Asks before the answers already given to the conflicts are lost.
pub fn ask_abort(model: &Entity<RepoModel>, operation: Operation, window: &mut Window, cx: &mut App) {
    let name: String = operation.name().to_lowercase();
    let prompt: Prompt = Prompt::new(text!("Abort the {name}?", name), tr("Abort"))
        .message(text!(
            "The branch and its files go back to what they were before the {name}. Conflicts that you already resolved are lost.", name))
        .danger();
    let model: Entity<RepoModel> = model.clone();
    prompt::open(prompt, window, cx, move |_, _, cx| {
        model.update(cx, |model, cx| model.git(later("Aborting…"), &[operation.command(), "--abort"], cx));
    });
}
