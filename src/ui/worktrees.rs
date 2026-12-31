//! Opens, adds and removes the other folders of a repository.

use super::model::{ModelEvent, RepoModel};
use super::prompt::{self, Prompt};
use super::widgets::{MenuEntry as _, NOT_ON_DISK, path_menus};
use gpui::{App, Context, Entity, Task, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::git::worktrees::{self, Worktree};
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn name_of(worktree: &Worktree) -> String {
    worktree.path.file_name().unwrap_or(worktree.path.as_os_str()).to_string_lossy().into_owned()
}

pub fn open(model: &Entity<RepoModel>, worktree: &Worktree, cx: &mut App) {
    if worktree.is_current || worktree.is_missing { return; }
    let path: PathBuf = worktree.path.clone();
    model.update(cx, |_, cx| cx.emit(ModelEvent::OpenRepository(path)));
}

/// Asks for the folder where a branch goes, then opens it in its own tab.
pub fn ask_new(model: &Entity<RepoModel>, kind: RefKind, name: &str, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let local: String = match state.snapshot.refs.split_remote(name) {
        Some((_, local)) if kind == RefKind::Remote => local.to_owned(),
        _ => name.to_owned(),
    };
    let main: &Path = state.worktrees.first().map_or(&state.workdir, |main| &main.path);
    let suggested: String = worktrees::suggested_path(main, &local).to_string_lossy().into_owned();
    let prompt: Prompt = Prompt::new(tr("New worktree"), tr("Create and open"))
        .message(text!(
            "{local} gets a folder of its own, and this one stays on its branch. Both share the same repository: a commit made \
             in one is in the other.", local))
        .input(tr("Folder"), suggested)
        .check(|path| worktrees::check_folder(Path::new(path)));
    let (model, name): (Entity<RepoModel>, String) = (model.clone(), name.to_owned());
    prompt::open(prompt, window, cx, move |path, window, cx| {
        let path: PathBuf = Path::new(&path).components().collect();
        let (name, folder): (String, PathBuf) = (name.clone(), path.clone());
        let task: Task<bool> = model.update(cx, |model, cx| {
            let refs: Arc<Refs> = model.snapshot.refs.clone();
            let job = move |workdir: &Path| worktrees::add(workdir, &refs, kind, &name, &folder);
            model.execute(later("Creating the worktree…"), None, job, cx)
        });
        let model: Entity<RepoModel> = model.clone();
        window
            .spawn(cx, async move |cx| {
                if !task.await { return; }
                let _ = cx.update(|_, cx| model.update(cx, |_, cx| cx.emit(ModelEvent::OpenRepository(path))));
            })
            .detach();
    });
}

pub fn worktree_menu(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    worktree: &Worktree,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let not_open: Option<&'static str> = match worktree {
        Worktree { is_current: true, .. } => Some(tr("It is the one on screen")),
        Worktree { is_missing: true, .. } => Some(NOT_ON_DISK),
        _ => None,
    };
    let kept: Option<&'static str> = match worktree {
        Worktree { is_main: true, .. } => Some(tr("The repository itself is in this one")),
        Worktree { is_current: true, .. } => Some(tr("Open another one to remove it")),
        _ => None,
    };
    let (opened, removed): (Entity<RepoModel>, Entity<RepoModel>) = (model.clone(), model.clone());
    let (shown, asked): (Worktree, Worktree) = (worktree.clone(), worktree.clone());
    let menu: PopupMenu = menu
        .item(PopupMenuItem::new(tr("Open")).on_choose(move |_, _, cx| open(&opened, &shown, cx)).unless(not_open))
        .item(PopupMenuItem::destructive(tr("Remove")).on_choose(move |_, window, cx| ask_remove(&removed, &asked, window, cx)).unless(kept))
        .separator();
    path_menus(menu, model, vec![worktree.path.to_string_lossy().into_owned()], window, cx)
}

fn ask_remove(model: &Entity<RepoModel>, worktree: &Worktree, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    let path: PathBuf = worktree.path.clone();
    let remove = move |cx: &mut App| {
        let (path, folder): (PathBuf, PathBuf) = (path.clone(), path.clone());
        model.update(cx, |model, cx| {
            let job = move |workdir: &Path| worktrees::remove(workdir, &folder);
            let task: Task<bool> = model.execute(later("Removing the worktree…"), None, job, cx);
            cx.spawn(async move |this, cx| {
                if !task.await { return; }
                let _ = this.update(cx, |_, cx| cx.emit(ModelEvent::WorktreeRemoved(path)));
            })
            .detach();
        });
    };
    if worktree.is_missing { return remove(cx); }
    let prompt: Prompt = Prompt::new(text!("Remove the worktree {name}?", name = name_of(worktree)), tr("Remove"))
        .message(
            tr("Its folder is deleted for good, along with the files that Git ignores in it. The branch and its commits stay. \
             Nothing is deleted when something there is not committed."),
        )
        .folder(worktree.path.clone())
        .danger();
    prompt::open(prompt, window, cx, move |_, _, cx| remove(cx));
}
