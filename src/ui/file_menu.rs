//! Menu of a file or a folder, the same wherever it is shown. Entries that make no sense in a place are left out, and the
//! ones that its state does not allow are grayed out.

use super::diff_panel::DiffPanel;
use super::file_icons::file_icon;
use super::files_panel::MAX_OPENED;
use super::layout::is_simple;
use super::model::{Document, ModelEvent, RepoModel, native_path};
use super::patching;
use super::prompt::{self, Prompt};
use super::theme::{FOLDER, rgb};
use super::widgets::{NOT_ON_DISK, MenuEntry as _, icon, path_menus};
use gpui::{AnyElement, App, ClickEvent, Context, Entity, IntoElement as _, Window, prelude::FluentBuilder as _, px};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use mx_git_viewer::filesystem::shell::{self, Copied};
use mx_git_viewer::filesystem;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::git::touched::is_in_other_repository;
use mx_git_viewer::images::is_image;
use mx_git_viewer::language::{counted, tr};
use mx_git_viewer::text;
use std::path::PathBuf;

/// `path` ends with a slash for a folder, and is empty for the one of the repository. `tab` is the one that the menu is
/// about, missing in the list of files.
pub fn file_menu(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    path: &str,
    tab: Option<&Entity<DiffPanel>>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state: &RepoModel = model.read(cx);
    let shown: Option<&Document> = tab.map(|tab| &tab.read(cx).document);
    // opened from somewhere else, so it only is a tab
    if shown.is_some_and(Document::is_outside) { return path_menus(menu, model, vec![path.to_owned()], window, cx); }
    // a submodule is one that has a change of its own
    let is_folder: bool = path.is_empty() || path.ends_with('/') || state.workdir.join(path).is_dir();
    let is_root: bool = path.is_empty();
    let is_on_disk: bool = state.workdir.join(path).exists();
    let change: Option<FileChange> = state.change_of(path).cloned();
    let is_new: bool =
        change.as_ref().is_some_and(|change| matches!(change.kind, ChangeKind::Untracked | ChangeKind::Added));
    let missing: Option<&'static str> = (!is_on_disk).then_some(NOT_ON_DISK);
    let no_history: Option<&'static str> = match state.is_repository() {
        false => Some(tr("This folder is not a repository")),
        true if is_in_other_repository(&state.workdir, path.trim_end_matches('/')) => {
            Some(tr("It belongs to a submodule, which has its own history"))
        }
        true => is_new.then_some(tr("No commit has it yet")),
    };
    let no_diff: &str = if change.is_some() { tr("It is the one on screen") } else { tr("Nothing changed since the last commit") };
    let file: Option<Document> = (is_on_disk && !is_folder).then(|| Document::File { path: path.to_owned() });
    let diff: Option<Document> = change.map(|change| Document::Diff { source: DiffSource::Worktree, change });
    let is_elsewhere =
        |document: &Document| shown.is_none_or(|shown| !shown.is_same(document));

    let open = |label: &'static str, document: Option<Document>, reason: &'static str| {
        let model: Entity<RepoModel> = model.clone();
        let refusal: Option<&'static str> = document.is_none().then_some(reason);
        PopupMenuItem::new(label)
            .on_choose(move |_, _, cx| {
                let Some(document) = document.clone() else { return };
                model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
            })
            .unless(refusal)
    };
    let entry = |label: &'static str, refusal: Option<&'static str>, run: fn(&Entity<RepoModel>, &str, &mut Window, &mut App)| {
        let (model, path): (Entity<RepoModel>, String) = (model.clone(), path.to_owned());
        PopupMenuItem::new(label).on_choose(move |_, window, cx| run(&model, &path, window, cx)).unless(refusal)
    };

    let blame = tab.and_then(|tab| Some((tab.clone(), tab.read(cx).blame(cx)?)));
    let is_file_shown: bool = matches!(shown, Some(Document::File { .. }));
    let is_in_list: bool = shown.is_none();
    let mut menu: PopupMenu = menu;
    if patching::is_patch(path) && !is_folder && state.is_repository() && !is_simple(cx) {
        let file: PathBuf = native_path(&state.workdir, path);
        let model: Entity<RepoModel> = model.clone();
        menu = menu
            .item(PopupMenuItem::new(tr("Import this patch")).on_choose(move |_, window, cx| patching::open(&model, file.clone(), window, cx)).unless(missing))
            .separator();
    }
    if !is_root {
        menu = menu
            .when(is_in_list && !is_folder, |menu| menu.item(open(tr("Open"), file.clone(), NOT_ON_DISK)).separator())
            .when(!is_in_list && !is_file_shown && !is_folder, |menu| menu.item(open(tr("Show file"), file, NOT_ON_DISK)))
            .item(open(tr("Show diff"), diff.filter(is_elsewhere), no_diff))
            .item(entry(tr("Show history"), no_history, |model, path, _, cx| {
                model.update(cx, |model, cx| model.show_history(path.to_owned(), cx));
            }))
            .map(|menu| match blame {
                Some((tab, (is_on, refusal))) => {
                    let model: Entity<RepoModel> = model.clone();
                    let run = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let document: Document = tab.read(cx).document.clone();
                        // the tab can be behind another one
                        model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
                        tab.update(cx, |tab, cx| tab.set_blamed(!is_on, cx));
                    };
                    let label: &str = if is_on { tr("Hide blame") } else { tr("Show blame") };
                    menu.item(PopupMenuItem::new(label).on_choose(run).unless(refusal))
                }
                None if is_folder || is_image(path) || is_simple(cx) => menu,
                None => menu.item(entry(tr("Show blame"), missing.or(no_history), |model, path, _, cx| {
                    model.update(cx, |_, cx| cx.emit(ModelEvent::Blame(path.to_owned())));
                })),
            })
            .separator();
    }
    if is_in_list {
        let (made, directory): (Entity<RepoModel>, String) = (model.clone(), directory_of(path).to_owned());
        if is_folder {
            menu = menu
                .submenu(tr("New…"), window, cx, move |menu, _, _| new_entries(menu, &made, &directory))
                .separator();
        }
        menu = menu
            .when(!is_root, |menu| {
                menu.item(entry(tr("Cut"), missing, |model, path, _, cx| copy(model, &[path.to_owned()], true, cx)))
                    .item(entry(tr("Copy"), missing, |model, path, _, cx| copy(model, &[path.to_owned()], false, cx)))
            })
            .item(entry(tr("Paste"), (!shell::has_files()).then_some(tr("The clipboard has no file")), |model, path, _, cx| paste(model, path, cx)))
            .when(!is_root, |menu| {
                menu.item(entry(tr("Duplicate"), missing, |model, path, _, cx| duplicate(model, &[path.to_owned()], cx)))
            })
            .separator();
    }
    if !is_root {
        let (deleted, target): (Entity<RepoModel>, [String; 1]) = (model.clone(), [path.to_owned()]);
        let delete: PopupMenuItem = PopupMenuItem::destructive(tr("Delete"))
            .on_choose(move |_, window, cx| ask_delete(&deleted, &target, window, cx))
            .unless(missing);
        menu = menu
            .item(entry(tr("Rename"), missing, ask_rename))
            .item(delete)
            .separator();
    }
    path_menus(menu, model, vec![path.to_owned()], window, cx)
}

/// Same, for several files and folders of the list. What only makes sense for one of them is left out.
pub fn entries_menu(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    paths: Vec<String>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let workdir: PathBuf = model.read(cx).workdir.clone();
    let missing: Option<&'static str> =
        (!paths.iter().any(|path| workdir.join(path).exists())).then_some(NOT_ON_DISK);
    let entry = |label: &'static str, run: fn(&Entity<RepoModel>, &[String], &mut Window, &mut App)| {
        let (model, paths): (Entity<RepoModel>, Vec<String>) = (model.clone(), paths.clone());
        PopupMenuItem::new(label).on_choose(move |_, window, cx| run(&model, &paths, window, cx)).unless(missing)
    };
    let (deleted, targets): (Entity<RepoModel>, Vec<String>) = (model.clone(), paths.clone());
    let delete: PopupMenuItem = PopupMenuItem::destructive(tr("Delete"))
        .on_choose(move |_, window, cx| ask_delete(&deleted, &targets, window, cx))
        .unless(missing);
    let has_files: bool = paths.iter().any(|path| !path.ends_with('/'));
    let menu: PopupMenu = menu
        .when(has_files, |menu| menu.item(entry(tr("Open"), |model, paths, _, cx| open_files(model, paths, cx))).separator())
        .item(entry(tr("Cut"), |model, paths, _, cx| copy(model, paths, true, cx)))
        .item(entry(tr("Copy"), |model, paths, _, cx| copy(model, paths, false, cx)))
        .item(entry(tr("Duplicate"), |model, paths, _, cx| duplicate(model, paths, cx)))
        .separator()
        .item(delete)
        .separator();
    path_menus(menu, model, paths, window, cx)
}

fn open_files(model: &Entity<RepoModel>, paths: &[String], cx: &mut App) {
    model.update(cx, |_, cx| {
        for path in paths.iter().filter(|path| !path.ends_with('/')).take(MAX_OPENED) {
            cx.emit(ModelEvent::Open(Document::File { path: path.clone() }));
        }
    });
}

/// What can be made in a folder.
pub fn new_entries(menu: PopupMenu, model: &Entity<RepoModel>, directory: &str) -> PopupMenu {
    let entry = |label: &'static str, is_folder: bool| {
        let (model, directory): (Entity<RepoModel>, String) = (model.clone(), directory.to_owned());
        PopupMenuItem::new(label).on_choose(move |_, window, cx| ask_new(&model, &directory, is_folder, window, cx))
    };
    menu.item(entry(tr("File"), false)).item(entry(tr("Folder"), true))
}

/// Folder that a new file goes into, next to a file or inside of a folder.
fn directory_of(path: &str) -> &str {
    path.rfind('/').map_or("", |end| &path[..=end])
}

fn name_of(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

pub fn copy(model: &Entity<RepoModel>, paths: &[String], is_cut: bool, cx: &mut App) {
    model.update(cx, |model, cx| {
        let paths: Vec<PathBuf> = paths.iter().map(|path| native_path(&model.workdir, path)).collect();
        if let Err(error) = shell::copy_files(&Copied { paths, is_cut }) {
            model.notice(format!("{error:#}"), true, cx);
        }
    });
}

/// Puts the files of the clipboard next to a file, or inside of a folder.
pub fn paste(model: &Entity<RepoModel>, path: &str, cx: &mut App) {
    model.update(cx, |model, cx| model.paste_files(directory_of(path).to_owned(), cx));
}

pub fn duplicate(model: &Entity<RepoModel>, paths: &[String], cx: &mut App) {
    model.update(cx, |model, cx| model.duplicate_entries(paths.to_vec(), cx));
}

/// Icon that a name being typed gives.
fn icon_of(is_folder: bool) -> fn(&str) -> AnyElement {
    match is_folder {
        true => |_| icon("folder", px(16.), rgb(FOLDER)).into_any_element(),
        false => |name| file_icon(name.rsplit(['/', '\\']).next().unwrap_or_default()),
    }
}

fn ask_new(model: &Entity<RepoModel>, directory: &str, is_folder: bool, window: &mut Window, cx: &mut App) {
    let (model, directory): (Entity<RepoModel>, String) = (model.clone(), directory.to_owned());
    let title: &str = if is_folder { tr("New folder") } else { tr("New file") };
    let mut prompt: Prompt = Prompt::new(title, tr("Create"))
        .input(tr("Name"), "")
        .icon(icon_of(is_folder))
        .check(|name| name.split(['/', '\\']).try_for_each(filesystem::check_name));
    if !directory.is_empty() {
        prompt = prompt.message(text!("In {value}", value = directory.trim_end_matches('/')));
    }
    prompt::open(prompt, window, cx, move |name, _, cx| {
        model.update(cx, |model, cx| model.create_entry(directory.clone(), name, is_folder, cx));
    });
}

pub fn ask_rename(model: &Entity<RepoModel>, path: &str, window: &mut Window, cx: &mut App) {
    let name: &str = name_of(path);
    // the extension rarely changes
    let kept: usize = if path.ends_with('/') { name.len() } else { name.rfind('.').filter(|&dot| dot > 0).unwrap_or(name.len()) };
    let prompt: Prompt = Prompt::new(text!("Rename {name}", name), tr("Rename"))
        .input(tr("New name"), name)
        .select(0..kept)
        .icon(icon_of(path.ends_with('/')))
        .check(filesystem::check_name);
    let (model, path): (Entity<RepoModel>, String) = (model.clone(), path.to_owned());
    prompt::open(prompt, window, cx, move |name, _, cx| {
        model.update(cx, |model, cx| model.rename_entry(path.clone(), name, cx));
    });
}

pub fn ask_delete(model: &Entity<RepoModel>, paths: &[String], window: &mut Window, cx: &mut App) {
    let folders: usize = paths.iter().filter(|path| path.ends_with('/')).count();
    let files: usize = paths.len() - folders;
    let all_files: String = counted(files, "1 file", "{count} files");
    let all_folders: String = counted(folders, "1 folder", "{count} folders");
    let (what, message): (String, &str) = match paths {
        [] => return,
        [path] if folders == 1 => (name_of(path).to_owned(), tr("This folder and everything in it go to the recycle bin.")),
        [path] => (name_of(path).to_owned(), tr("This file goes to the recycle bin.")),
        _ if folders == 0 => (all_files, tr("These files go to the recycle bin.")),
        _ if files == 0 => (all_folders, tr("These folders and everything in them go to the recycle bin.")),
        _ => (
            text!("{folders} and {files}", folders = all_folders, files = all_files),
            tr("They go to the recycle bin, with everything in the folders."),
        ),
    };
    let prompt: Prompt = Prompt::new(text!("Delete {what}?", what), tr("Delete")).message(message).danger();
    let (model, paths): (Entity<RepoModel>, Vec<String>) = (model.clone(), paths.to_vec());
    prompt::open(prompt, window, cx, move |_, _, cx| {
        model.update(cx, |model, cx| model.delete_entries(paths.clone(), cx));
    });
}
