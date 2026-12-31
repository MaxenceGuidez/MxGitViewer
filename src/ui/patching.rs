//! Exports changes and commits in patches, and imports the ones of others.

use super::details_panel::count_label;
use super::file_picker::{Entry, FilePicker, Files};
use super::model::RepoModel;
use super::prompt::{self, Prompt};
use super::widgets::notify;
use gpui::{App, Entity, PathPromptOptions, Task, Window};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::patches::{self, Patch, PatchedFile};
use mx_git_viewer::git::rewrite::Outcome;
use mx_git_viewer::git::status::{ChangeKind, FileChange, split_path};
use mx_git_viewer::language::{counted, later, tr, tr_error};
use mx_git_viewer::text;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Files and commits that the question names.
const LISTED: usize = 10;

pub fn is_patch(path: &str) -> bool {
    let extension: Option<&str> = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| ["patch", "diff"].iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

pub fn export_commit(model: &Entity<RepoModel>, id: ObjectId, subject: &str, window: &mut Window, cx: &mut App) {
    save(model, patches::suggested_name(subject), move |workdir, file| patches::save_commit(workdir, id, file), window, cx);
}

/// Changes that a patch can hold.
pub fn exportable(changes: &[FileChange]) -> impl Iterator<Item = &FileChange> {
    changes.iter().filter(|change| change.kind != ChangeKind::Conflicted && !change.is_repository())
}

/// Asks which changes to export among all of them, starting with some. `name` is the one of their changelist, when they are
/// all of it.
pub fn export_changes(model: &Entity<RepoModel>, changes: &[FileChange], name: Option<&str>, window: &mut Window, cx: &mut App) {
    let entries: Vec<Entry> = exportable(&model.read(cx).status.changes).map(Entry::from).collect();
    let selected: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    let whole: Option<(String, Vec<String>)> = name.map(|name| (name.to_owned(), selected.clone()));
    let model: Entity<RepoModel> = model.clone();
    FilePicker::new(Files::Listed(entries), tr("Export"))
        .message(tr("The changes of the selected files go in a file, that you can send or keep. Your files stay as they are."))
        .selected(selected)
        .open(tr("Export as patch"), window, cx, move |selection, window, cx| {
            let files: &[String] = &selection.files;
            let name: String = match (&whole, files) {
                (Some((name, all)), _) if all.len() == files.len() && all.iter().all(|path| files.contains(path)) => name.clone(),
                (_, [path]) => split_path(path).1.to_owned(),
                _ => String::new(),
            };
            let changes = files.iter().filter_map(|path| model.read(cx).change_of(path));
            let paths: Vec<String> = changes.flat_map(FileChange::all_paths).cloned().collect();
            save(&model, patches::suggested_name(&name), move |workdir, file| patches::save_changes(workdir, &paths, file), window, cx);
        });
}

/// Asks where to write a patch, beside the repository at first.
fn save(
    model: &Entity<RepoModel>,
    name: String,
    job: impl FnOnce(&Path, &Path) -> anyhow::Result<()> + Send + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let model: Entity<RepoModel> = model.clone();
    let workdir: PathBuf = model.read(cx).workdir.clone();
    let answer = cx.prompt_for_new_path(workdir.parent().unwrap_or(&workdir), Some(&name));
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(file))) = answer.await else { return };
            let name: String = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let _ = cx.update(|_, cx| {
                let done: String = text!("{name} is exported", name);
                model.update(cx, |model, cx| {
                    let job = move |workdir: &Path| job(workdir, &file);
                    model.execute(later("Exporting…"), Some(done.into()), job, cx).detach();
                });
            });
        })
        .detach();
}

/// Asks for a patch, then what to do with it.
pub fn pick(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let options: PathPromptOptions =
        PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Import patch").into()) };
    let answer = cx.prompt_for_paths(options);
    let model: Entity<RepoModel> = model.clone();
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(files))) = answer.await else { return };
            let Some(file) = files.into_iter().next() else { return };
            let _ = cx.update(|window, cx| open(&model, file, window, cx));
        })
        .detach();
}

/// Tells what a patch changes before anything does.
pub fn open(model: &Entity<RepoModel>, file: PathBuf, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    let workdir: PathBuf = model.read(cx).workdir.clone();
    let name: String = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let read: Task<anyhow::Result<Patch>> = cx.background_executor().spawn(async move { patches::read(&workdir, &file) });
    window
        .spawn(cx, async move |cx| {
            let patch: anyhow::Result<Patch> = read.await;
            let _ = cx.update(|window, cx| match patch {
                Ok(patch) => ask(&model, &name, patch, window, cx),
                Err(error) => notify(tr_error(&format!("{error:#}")), true, window, cx),
            });
        })
        .detach();
}

fn ask(model: &Entity<RepoModel>, name: &str, patch: Patch, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let can_commit: bool = !patch.commits.is_empty() && state.in_progress().is_none() && state.has_head();
    let files: String = count_label(patch.files.len());
    let listed: Vec<(String, String)> = patch.files.iter().take(LISTED).map(|file| (lines_of(file), file.path.clone())).collect();
    let hidden: usize = patch.files.len().saturating_sub(LISTED);
    let title: String = text!("Import {name}?", name);
    let patch: Arc<Patch> = Arc::new(patch);
    let changing = {
        let (model, patch): (Entity<RepoModel>, Arc<Patch>) = (model.clone(), patch.clone());
        move |_: String, _: &mut Window, cx: &mut App| {
            let patch: Arc<Patch> = patch.clone();
            model.update(cx, |model, cx| {
                model.execute(later("Importing…"), None, move |workdir| patches::apply(workdir, &patch), cx).detach();
            });
        }
    };
    if !can_commit {
        let prompt: Prompt = Prompt::new(title, tr("Import"))
            .message(text!("It changes {files}. Nothing is committed, and nothing changes when it does not fit.", files))
            .commits(listed, hidden);
        return prompt::open(prompt, window, cx, changing);
    }
    let commits: String = match patch.commits.as_slice() {
        [subject] => format!("“{subject}”"),
        commits => counted(commits.len(), "1 commit", "{count} commits"),
    };
    let prompt: Prompt = Prompt::new(title, tr("Add the commits"))
        .message(text!(
            "It has {commits}, and changes {files}. Add it to your branch with its author and its message, or only change the \
             files. Nothing changes when it does not fit.", commits, files))
        .commits(listed, hidden)
        .alternative(tr("Only change the files"), changing);
    let model: Entity<RepoModel> = model.clone();
    prompt::open(prompt, window, cx, move |_, _, cx| {
        let patch: Arc<Patch> = patch.clone();
        let job = move |workdir: &Path, git_dir: &Path| -> anyhow::Result<Outcome> { patches::commit(workdir, git_dir, &patch) };
        model.update(cx, |model, cx| model.rewrite_with(later("Importing…"), None, job, cx).detach());
    });
}

fn lines_of(file: &PatchedFile) -> String {
    file.lines.map_or_else(|| "···".to_owned(), |(added, removed)| format!("+{added} −{removed}"))
}
