//! What takes commits back or changes them, with the questions that come first.

use super::commit_panel::keep_copies;
use super::layout::is_expert;
use super::model::{ForcePush, Line, RepoModel};
use super::prompt::{self, Prompt};
use super::rebase_dialog::RebaseDialog;
use super::theme::*;
use super::widgets::notify;
use gpui::{App, Entity, ParentElement as _, SharedString, Styled as _, Task, Window, div};
use gpui_component::menu::PopupMenuItem;
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::log::Commit;
use mx_git_viewer::git::rewrite::{self, Action, Outcome, Plan, Step};
use mx_git_viewer::git::status::FileChange;
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::text;
use std::path::Path;

/// Commits that a question lists by name.
const LISTED: usize = 8;

/// Entry of a menu that rewrites a commit. One that is pushed only has it in the expert interface.
pub fn entry(label: &'static str, is_pushed: bool, cx: &App) -> Option<PopupMenuItem> {
    if !is_pushed { return Some(PopupMenuItem::new(label)); }
    is_expert(cx).then(|| expert_entry(label))
}

/// Entry that changes what others may already have.
pub fn expert_entry(label: impl Into<SharedString>) -> PopupMenuItem {
    let label: SharedString = label.into();
    let name: SharedString = label.clone();
    PopupMenuItem::element(move |_, _| div().flex_1().text_color(rgb(EXPERT)).child(label.clone())).accessibility_label(name)
}

/// Why a rebase cannot reach a commit.
pub fn refusal(model: &RepoModel, id: &ObjectId, in_head: bool) -> Option<&'static str> {
    if let Some(reason) = model.in_progress() { return Some(reason); }
    if !in_head { return Some(NOT_IN_BRANCH); }
    model.line_to(id).is_none().then_some(tr("A rebase cannot go through a merge, and there is one from here to your last commit"))
}

pub const NOT_IN_BRANCH: &str = later("Your branch does not have this commit");

/// Takes the last commit back. Its changes wait to be committed again.
pub fn undo_commit(model: &Entity<RepoModel>, id: ObjectId, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let Some(row) = state.snapshot.row_of(&id) else { return };
    let commit: &Commit = state.snapshot.commit_at(row);
    let is_merge: bool = commit.is_merge();
    let Some(&parent) = commit.parents(&state.snapshot.extra_parents).first() else { return };
    let parent: ObjectId = state.snapshot.commits[parent as usize].id;
    let undone: Entity<RepoModel> = model.clone();
    let undo = move |push: Option<ForcePush>, window: &mut Window, cx: &mut App| {
        let task: Task<bool> = undone.update(cx, |model, cx| {
            model.rewrite(later("Undoing…"), move |workdir, git_dir| rewrite::reset(workdir, git_dir, "--soft", parent), cx)
        });
        offer_force_push(&undone, push, task, window, cx);
    };
    if !state.is_pushed(&id) { return undo(None, window, cx); }
    let push: Option<ForcePush> = state.force_push_over(Some(&parent));
    let reverted: Entity<RepoModel> = model.clone();
    let prompt: Prompt = Prompt::new(tr("Undo a commit that is pushed?"), tr("Undo"))
        .message(
            tr("Undoing takes the commit away and keeps its changes. Reverting adds a commit that does the opposite instead, \
             which is safe for everyone."),
        )
        .warning(tr("It is already on the server, and only a force push takes it back there."))
        .alternative(tr("Revert instead"), move |_, _, cx| {
            let hash: String = id.to_string();
            reverted.update(cx, |model, cx| model.git(later("Reverting…"), &revert_args(&hash, is_merge), cx));
        });
    prompt::open(prompt, window, cx, move |_, window, cx| undo(push.clone(), window, cx));
}

pub fn revert_args(hash: &str, is_merge: bool) -> Vec<&str> {
    if is_merge { vec!["revert", "--no-edit", "-m", "1", hash] } else { vec!["revert", "--no-edit", hash] }
}

/// `target` is the name of what moves: the current branch, or HEAD.
pub fn ask_reset(model: &Entity<RepoModel>, id: ObjectId, target: &str, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let loses_pushed: bool = state.loses_pushed(&id);
    let push: Option<ForcePush> =
        if loses_pushed && is_expert(cx) { state.force_push_over(Some(&id)) } else { None };
    let warning: Option<&'static str> = loses_pushed.then_some(match push {
        None => tr("Some of these commits are already on the server: the next pull brings them back."),
        Some(_) => tr("Some of these commits are already on the server, and only a force push takes them back there."),
    });
    let resetting = |mode: &'static str| {
        let (model, push): (Entity<RepoModel>, Option<ForcePush>) = (model.clone(), push.clone());
        move |_: String, window: &mut Window, cx: &mut App| {
            let task: Task<bool> = model.update(cx, |model, cx| {
                let lost: Vec<FileChange> = if mode == "--hard" { model.status.changes.clone() } else { Vec::new() };
                let reset = move |workdir: &Path, git_dir: &Path| {
                    keep_copies(workdir, &lost)?;
                    rewrite::reset(workdir, git_dir, mode, id)
                };
                model.rewrite(later("Resetting…"), reset, cx)
            });
            offer_force_push(&model, push.clone(), task, window, cx);
        }
    };
    let mut prompt: Prompt = Prompt::new(text!("Reset {target} to {value}?", target, value = id.to_hex_with_len(8)), tr("Keep changes"))
        .message(text!(
            "The commits after this one leave {target}. Keep what they changed, to commit it again, or discard it along with \
             your uncommitted changes: the files that you changed go to the recycle bin.", target))
        .alternative(tr("Discard changes"), resetting("--hard"));
    if let Some(warning) = warning {
        prompt = prompt.warning(warning);
    }
    prompt::open(prompt, window, cx, resetting("--soft"));
}

/// Reads the messages of the commits from the last one down to `id`, then goes on.
fn with_steps(
    model: &Entity<RepoModel>,
    id: ObjectId,
    window: &mut Window,
    cx: &mut App,
    go_on: impl FnOnce(Line, Vec<Step>, &mut Window, &mut App) + 'static,
) {
    let state: &RepoModel = model.read(cx);
    let Some(line) = state.line_to(&id) else { return };
    let (workdir, ids): (std::path::PathBuf, Vec<ObjectId>) = (state.workdir.clone(), line.commits.clone());
    let read: Task<anyhow::Result<Vec<Step>>> =
        cx.background_executor().spawn(async move { rewrite::read_steps(&workdir, &ids) });
    window
        .spawn(cx, async move |cx| {
            let steps: anyhow::Result<Vec<Step>> = read.await;
            let _ = cx.update(|window, cx| match steps {
                Ok(steps) => go_on(line, steps, window, cx),
                Err(error) => notify(format!("{error:#}"), true, window, cx),
            });
        })
        .detach();
}

pub fn ask_reword(model: &Entity<RepoModel>, id: ObjectId, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    with_steps(&model.clone(), id, window, cx, move |line, steps, window, cx| {
        let mut prompt: Prompt =
            Prompt::new(text!("Reword {value}", value = id.to_hex_with_len(8)), tr("Reword"))
                .text(tr("Commit message"), steps[0].message.clone());
        if line.is_pushed(&id) {
            prompt = prompt.warning(tr(ALREADY_PUSHED));
        }
        prompt::open(prompt, window, cx, move |message, window, cx| {
            let mut steps: Vec<Step> = steps.clone();
            steps[0].message = message;
            run(&model, later("Rewording…"), &line, steps, window, cx);
        });
    });
}

const REWRITTEN: &str = later("Commits rewritten. \"Undo last rewrite\", on the last one, takes them back.");
const ALREADY_PUSHED: &str = later("It is already on the server, and only a force push changes it there.");

pub fn ask_drop(model: &Entity<RepoModel>, id: ObjectId, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    with_steps(&model.clone(), id, window, cx, move |line, steps, window, cx| {
        let subject: String = steps[0].message.lines().next().unwrap_or_default().to_owned();
        let mut prompt: Prompt = Prompt::new(tr("Drop this commit?"), tr("Drop"))
            .message(tr("The commit leaves the branch with everything it changed. The later ones stay."))
            .commits(vec![(id.to_hex_with_len(8).to_string(), subject)], 0)
            .danger();
        if line.is_pushed(&id) {
            prompt = prompt.warning(tr(ALREADY_PUSHED));
        }
        prompt::open(prompt, window, cx, move |_, window, cx| {
            let mut steps: Vec<Step> = steps.clone();
            steps[0].action = Action::Drop;
            run(&model, later("Dropping…"), &line, steps, window, cx);
        });
    });
}

pub fn open_rebase(model: &Entity<RepoModel>, id: ObjectId, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    with_steps(&model.clone(), id, window, cx, move |line, steps, window, cx| {
        RebaseDialog::open(model, line, steps, window, cx);
    });
}

/// Rewrites the commits, then offers to send them where the old ones already are.
pub fn run(
    model: &Entity<RepoModel>,
    label: &'static str,
    line: &Line,
    steps: Vec<Step>,
    window: &mut Window,
    cx: &mut App,
) {
    let plan: Plan = Plan { head: line.head(), line: line.commits.clone(), steps, includes_pushed: is_expert(cx) };
    let untouched: usize = plan.untouched();
    let Some(first) = plan.line.get(untouched).copied() else { return };
    let kept: Option<ObjectId> = untouched.checked_sub(1).map(|last| plan.line[last]).or(line.parent);
    let push: Option<ForcePush> =
        if line.is_pushed(&first) { model.read(cx).force_push_over(kept.as_ref()) } else { None };
    let task: Task<bool> = model.update(cx, |model, cx| {
        model.rewrite_with(label, Some(tr(REWRITTEN)), move |workdir, git_dir| rewrite::rewrite(workdir, git_dir, &plan), cx)
    });
    offer_force_push(model, push, task, window, cx);
}

fn offer_force_push(
    model: &Entity<RepoModel>,
    push: Option<ForcePush>,
    task: Task<bool>,
    window: &mut Window,
    cx: &mut App,
) {
    let model: Entity<RepoModel> = model.clone();
    window
        .spawn(cx, async move |cx| {
            let is_done: bool = task.await;
            let Some(push) = push.filter(|_| is_done) else { return };
            let _ = cx.update(|window, cx| ask_force_push(&model, push, window, cx));
        })
        .detach();
}

/// Shows what the server loses, since nobody can bring it back from here.
pub fn ask_force_push(model: &Entity<RepoModel>, push: ForcePush, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    let ForcePush { upstream, lost, count, .. } = &push;
    let place: Option<(&str, &str)> = model.read(cx).snapshot.refs.split_remote(upstream);
    let is_shared: bool = place.is_some_and(|(_, branch)| matches!(branch, "main" | "master"));
    let leaving: String = counted(*count, "1 commit leaves", "{count} commits leave");
    let mut prompt: Prompt = Prompt::new(text!("Force push to {upstream}?", upstream), tr("Force push"))
        .message(text!(
            "Your branch replaces the one of the server, and {leaving} it. Nothing is sent if someone pushed meanwhile.", leaving))
        .commits(lost.iter().take(LISTED).cloned().collect(), lost.len().saturating_sub(LISTED))
        .cancel(tr("Not now"))
        .danger();
    if is_shared {
        prompt = prompt.warning(
            tr("This is the main branch: tell everyone who works on it, or the old commits come back with their next push."),
        );
    }
    prompt::open(prompt, window, cx, move |_, _, cx| {
        let push: ForcePush = push.clone();
        model.update(cx, |model, cx| model.force_push(push, cx));
    });
}

/// Goes back to the commits that were there before they were last rewritten.
pub fn restore(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let (Some(backup), Some(head)) = (state.backup(), state.snapshot.refs.head_target()) else { return };
    let restored: Entity<RepoModel> = model.clone();
    let restore = move |cx: &mut App| {
        restored
            .update(cx, |model, cx| {
                model.rewrite(later("Going back…"), move |workdir, git_dir| rewrite::restore(workdir, git_dir, head), cx)
            })
            .detach();
    };
    let loses_pushed: bool = state.back_loses_pushed();
    if backup.after == Some(head) && !loses_pushed { return restore(cx); }
    let mut prompt: Prompt = Prompt::new(tr("Go back to before the last rewrite?"), tr("Go back"))
        .message(text!(
            "The branch goes back to {value}. The commits you made since then leave it.", value = backup.before.to_hex_with_len(8)))
        .danger();
    if loses_pushed {
        prompt = prompt.warning(tr("Some of them are already on the server, and only a force push takes them back there."));
    }
    prompt::open(prompt, window, cx, move |_, _, cx| restore(cx));
}

/// Tells how a rewrite ended, when there is something to do about it.
pub fn advice(outcome: Outcome) -> Option<&'static str> {
    match outcome {
        Outcome::Done => None,
        Outcome::Conflicts => Some(
            tr("Some changes conflict. Resolve them in the changes, then continue or abort. Your uncommitted changes come \
             back at the end."),
        ),
        Outcome::Stopped => Some(
            tr("The rebase stopped after a commit. Change its files, then continue. Your uncommitted changes come back at \
             the end."),
        ),
        Outcome::Stashed => {
            Some(
                tr("Your uncommitted changes conflict with the new commits. Resolve them in the changes. They are also safe in \
                 the stashes, under the branches."),
            )
        }
    }
}
