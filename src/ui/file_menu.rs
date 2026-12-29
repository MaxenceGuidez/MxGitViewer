//! Menu of a file or a folder, the same wherever it is shown. Entries that make no sense in a place are left out, and the
//! ones that its state does not allow are grayed out.

use super::file_icons::file_icon;
use super::model::{Document, ModelEvent, RepoModel, native_path};
use super::prompt::{self, Prompt};
use super::theme::FOLDER;
use super::widgets::{NOT_ON_DISK, Refusable as _, icon, path_menus};
use gpui::{AnyElement, App, Context, Entity, IntoElement as _, SharedString, Window, prelude::FluentBuilder as _, px, rgb};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use mx_git_viewer::filesystem::shell::{self, Copied};
use mx_git_viewer::filesystem;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use std::path::PathBuf;

/// `path` ends with a slash for a folder, and is empty for the one of the repository. `shown` is the document of the tab
/// that the menu is about, missing in the list of files.
pub fn file_menu(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    path: &str,
    shown: Option<&Document>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state: &RepoModel = model.read(cx);
    // opened from somewhere else, so it only is a tab
    if shown.is_some_and(Document::is_outside) { return path_menus(menu, model, vec![path.to_owned()], window, cx); }
    let is_folder: bool = path.is_empty() || path.ends_with('/');
    let is_root: bool = path.is_empty();
    let is_on_disk: bool = state.workdir.join(path).exists();
    let change: Option<FileChange> = state.change_of(path).cloned();
    let is_new: bool =
        change.as_ref().is_some_and(|change| matches!(change.kind, ChangeKind::Untracked | ChangeKind::Added));
    let missing: Option<&'static str> = (!is_on_disk).then_some(NOT_ON_DISK);
    let no_history: Option<&'static str> = match state.is_repository() {
        false => Some("This folder is not a repository"),
        true => is_new.then_some("No commit has it yet"),
    };
    let no_diff: &str = if change.is_some() { "It is the one on screen" } else { "Nothing changed since the last commit" };
    let file: Option<Document> = (is_on_disk && !is_folder).then(|| Document::File { path: path.to_owned() });
    let diff: Option<Document> = change.map(|change| Document::Diff { source: DiffSource::Worktree, change });
    let is_elsewhere =
        |document: &Document| shown.is_none_or(|shown| !shown.is_same(document));

    let open = |label: &'static str, document: Option<Document>, reason: &'static str| {
        let model: Entity<RepoModel> = model.clone();
        let refusal: Option<&'static str> = document.is_none().then_some(reason);
        PopupMenuItem::new(label)
            .on_click(move |_, _, cx| {
                let Some(document) = document.clone() else { return };
                model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
            })
            .unless(refusal)
    };
    let entry = |label: &'static str, refusal: Option<&'static str>, run: fn(&Entity<RepoModel>, &str, &mut Window, &mut App)| {
        let (model, path): (Entity<RepoModel>, String) = (model.clone(), path.to_owned());
        PopupMenuItem::new(label).on_click(move |_, window, cx| run(&model, &path, window, cx)).unless(refusal)
    };

    let is_file_shown: bool = matches!(shown, Some(Document::File { .. }));
    let is_in_list: bool = shown.is_none();
    let mut menu: PopupMenu = menu;
    if !is_root {
        menu = menu
            .when(is_in_list && !is_folder, |menu| menu.item(open("Open", file.clone(), NOT_ON_DISK)).separator())
            .when(!is_in_list && !is_file_shown, |menu| menu.item(open("Show file", file, NOT_ON_DISK)))
            .item(open("Show diff", diff.filter(is_elsewhere), no_diff))
            .item(entry("Show history", no_history, |model, path, _, cx| {
                model.update(cx, |model, cx| model.show_history(path.to_owned(), cx));
            }))
            .separator();
    }
    if is_in_list {
        let (made, directory): (Entity<RepoModel>, String) = (model.clone(), directory_of(path).to_owned());
        if is_folder {
            menu = menu
                .submenu("New…", window, cx, move |menu, _, _| new_entries(menu, &made, &directory))
                .separator();
        }
        menu = menu
            .when(!is_root, |menu| {
                menu.item(entry("Cut", missing, |model, path, _, cx| copy(model, path, true, cx)))
                    .item(entry("Copy", missing, |model, path, _, cx| copy(model, path, false, cx)))
            })
            .item(entry("Paste", (!shell::has_files()).then_some("The clipboard has no file"), |model, path, _, cx| paste(model, path, cx)))
            .separator();
    }
    if !is_root {
        menu = menu
            .item(entry("Rename", missing, ask_rename))
            .item(entry("Delete", missing, ask_delete))
            .separator();
    }
    path_menus(menu, model, vec![path.to_owned()], window, cx)
}

/// What can be made in a folder.
pub fn new_entries(menu: PopupMenu, model: &Entity<RepoModel>, directory: &str) -> PopupMenu {
    let entry = |label: &'static str, is_folder: bool| {
        let (model, directory): (Entity<RepoModel>, String) = (model.clone(), directory.to_owned());
        PopupMenuItem::new(label).on_click(move |_, window, cx| ask_new(&model, &directory, is_folder, window, cx))
    };
    menu.item(entry("File", false)).item(entry("Folder", true))
}

/// Folder that a new file goes into, next to a file or inside of a folder.
fn directory_of(path: &str) -> &str {
    path.rfind('/').map_or("", |end| &path[..=end])
}

fn name_of(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

pub fn copy(model: &Entity<RepoModel>, path: &str, is_cut: bool, cx: &mut App) {
    model.update(cx, |model, cx| {
        let paths: Vec<PathBuf> = vec![native_path(&model.workdir, path)];
        if let Err(error) = shell::copy_files(&Copied { paths, is_cut }) {
            model.notice(format!("{error:#}"), true, cx);
        }
    });
}

/// Puts the files of the clipboard next to a file, or inside of a folder.
pub fn paste(model: &Entity<RepoModel>, path: &str, cx: &mut App) {
    model.update(cx, |model, cx| model.paste_files(directory_of(path).to_owned(), cx));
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
    let title: &str = if is_folder { "New folder" } else { "New file" };
    let mut prompt: Prompt = Prompt::new(title, "Create")
        .input("Name", "")
        .icon(icon_of(is_folder))
        .check(|name| name.split(['/', '\\']).try_for_each(filesystem::check_name));
    if !directory.is_empty() {
        prompt = prompt.message(format!("In {}", directory.trim_end_matches('/')));
    }
    prompt::open(prompt, window, cx, move |name, _, cx| {
        model.update(cx, |model, cx| model.create_entry(directory.clone(), name, is_folder, cx));
    });
}

pub fn ask_rename(model: &Entity<RepoModel>, path: &str, window: &mut Window, cx: &mut App) {
    let name: &str = name_of(path);
    // the extension rarely changes
    let kept: usize = if path.ends_with('/') { name.len() } else { name.rfind('.').filter(|&dot| dot > 0).unwrap_or(name.len()) };
    let prompt: Prompt = Prompt::new(format!("Rename {name}"), "Rename")
        .input("New name", name)
        .select(0..kept)
        .icon(icon_of(path.ends_with('/')))
        .check(filesystem::check_name);
    let (model, path): (Entity<RepoModel>, String) = (model.clone(), path.to_owned());
    prompt::open(prompt, window, cx, move |name, _, cx| {
        model.update(cx, |model, cx| model.rename_entry(path.clone(), name, cx));
    });
}

pub fn ask_delete(model: &Entity<RepoModel>, path: &str, window: &mut Window, cx: &mut App) {
    let message: SharedString = match path.ends_with('/') {
        true => "This folder and everything in it go to the recycle bin.".into(),
        false => "This file goes to the recycle bin.".into(),
    };
    let prompt: Prompt = Prompt::new(format!("Delete {}?", name_of(path)), "Delete").message(message).danger();
    let (model, path): (Entity<RepoModel>, String) = (model.clone(), path.to_owned());
    prompt::open(prompt, window, cx, move |_, _, cx| {
        model.update(cx, |model, cx| model.delete_entry(path.clone(), cx));
    });
}
