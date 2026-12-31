use super::details_panel::{count_label, secondary_label};
use super::inclusion::Inclusion;
use super::drops;
use super::file_picker::{Entry, FilePicker, Files};
use super::layout::{self, Divider, DraggedDivider, GAP, Resize, SharedLayout, appearance, is_expert, is_simple, layout, update_layout};
use super::model::{Document, ForcePush, ModelEvent, RepoModel, native_path};
use super::motion::{Asker, Cue, Motion, STASH, Slide, Unfold, beating, tucked};
use super::operation::{self, HAS_CONFLICTS};
use super::patching;
use super::prompt::{self, Prompt};
use super::push_dialog::ask_push;
use super::rewriting::offer_force_push;
use super::shortcuts::Shortcut;
use super::tips::tip;
use super::git_dialog::{GitDialog, is_git_missing};
use super::theme::*;
use super::tree::{Node, TreeRow, flat_rows, tree_rows};
use super::widgets::{
    hinted_text,
    DraggedLabel, MenuEntry as _, NOT_ON_DISK, button, checkbox, clicks, dragged_label, drawn_button, empty_state, file_label, icon, icon_button, panel_header,
    change_icon, close_button, explained, labelled_checkbox, menu_button, path_menus, refresh_button, selected_row, separator, toggle_button, toolbar, TextButton,
};
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Render, SharedString, Size, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, relative, uniform_list,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Enter, InputEvent, Textarea, TextareaState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::Disableable as _;
use mx_git_viewer::changelists::{self, Changelist, Edit, ListedChange, Source};
use mx_git_viewer::filesystem::shell;
use mx_git_viewer::git::command::{self, CommitRequest};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::ignore::ignore;
use mx_git_viewer::git::log::{Commit, Snapshot};
use mx_git_viewer::git::status::{ChangeKind, FileChange, Operation, split_path};
use mx_git_viewer::git::rewrite::{self, Outcome};
use mx_git_viewer::git::{ObjectId, stash, submodules};
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::{ConflictView, Panel, Zone};
use rustc_hash::FxHashSet;
use std::cmp::Ordering;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Why entries and buttons are greyed out.
const NO_NEW_FILE: &str = later("There is no new file");
const NOTHING_TO_ROLL_BACK: &str = later("There is nothing to roll back");

const FORM_MIN_HEIGHT: f32 = 150.;
const DRAFT_DELAY: Duration = Duration::from_millis(600);
/// Messages to take back.
const LAST_MESSAGES: usize = 15;
const PUSHED: &str = later("The server already has the last commit. Only the expert interface can amend it.");
const STASHING: &str = later("Stashing…");

#[derive(Clone, Debug)]
enum Row {
    /// A changelist, or the unversioned files when `list` is `None`.
    Section { list: Option<usize>, files: Vec<usize> },
    Tree { row: TreeRow },
}

#[derive(Clone, Debug, PartialEq)]
enum MenuTarget {
    Section(Option<usize>),
    Files,
}

#[derive(Clone)]
struct DraggedFiles(Vec<String>);

/// Changelist being moved, by its position.
#[derive(Clone)]
struct DraggedList {
    id: String,
    index: usize,
}

/// Last commit, while the changes are about to go in it.
struct Amending {
    id: ObjectId,
    is_pushed: bool,
    /// What was written before, which comes back after.
    draft: String,
}

pub struct CommitPanel {
    model: Entity<RepoModel>,
    message: Entity<TextareaState>,
    rows: Vec<Row>,
    collapsed: FxHashSet<String>,
    selected: FxHashSet<String>,
    anchor: Option<usize>,
    context: Option<MenuTarget>,
    motion: Motion,
    stashing: Motion,
    /// Set while a commit runs, with whether it is pushed next.
    committing: Option<bool>,
    amending: Option<Amending>,
    /// Writes the message a moment after the last key.
    drafting: Option<Task<()>>,
    /// The user does not want these submodules.
    is_missing_hidden: bool,
    unfold: Unfold,
    /// Grouping and interface the rows were made with.
    was_flat: bool,
    was_simple: bool,
    folding: Slide,
    /// Size of the panel, given by the one that places it.
    pub size: Size<f32>,
    resize: Option<Resize>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl CommitPanel {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message: Entity<TextareaState> = cx.new(|cx| hinted_text(later("Commit message"), window, cx));
        let draft: String = model.read(cx).draft.clone();
        if !draft.is_empty() {
            message.update(cx, |message, cx| message.set_value(draft, window, cx));
        }
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                match event {
                    ModelEvent::StatusChanged => this.rebuild(cx),
                    ModelEvent::Activity => {
                        let model: &RepoModel = this.model.read(cx);
                        let (is_refreshing, is_stashing): (bool, bool) = (model.is_refreshing(), model.is_running(STASHING));
                        this.motion.follow(is_refreshing, |this| &mut this.motion, cx);
                        this.stashing.follow(is_stashing, |this| &mut this.stashing, cx);
                    }
                    _ => {}
                }
            }),
            cx.observe_in(&model, window, |this, model, window, cx| {
                // another commit took its place
                let head: Option<ObjectId> = model.read(cx).snapshot.refs.head_target();
                let is_over: bool = this.committing.is_none()
                    && this.amending.as_ref().is_some_and(|amending| model.read(cx).in_progress().is_some() || head != Some(amending.id));
                if is_over {
                    this.stop_amending(window, cx);
                }
                cx.notify();
            }),
            cx.on_release(|this, cx| this.keep_draft(cx)),
            cx.on_app_quit(|this, cx| {
                this.keep_draft(cx);
                async {}
            }),
            cx.observe_global::<SharedLayout>(|this, cx| {
                if this.was_flat != layout(cx).is_changes_flat || this.was_simple != is_simple(cx) {
                    this.rebuild(cx);
                }
            }),
            cx.subscribe(&message, |this, _, event, cx| {
                if !matches!(event, InputEvent::Change) { return; }
                this.drafting = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DRAFT_DELAY).await;
                    let _ = this.update(cx, |this, cx| this.keep_draft(cx));
                }));
                cx.notify();
            }),
        ];
        let mut panel: Self = Self {
            model,
            message,
            rows: Vec::new(),
            collapsed: FxHashSet::default(),
            selected: FxHashSet::default(),
            anchor: None,
            context: None,
            motion: Motion::default(),
            stashing: Motion::default(),
            committing: None,
            amending: None,
            drafting: None,
            is_missing_hidden: false,
            unfold: Unfold::default(),
            was_flat: false,
            was_simple: false,
            folding: Slide::new(!layout(cx).is_changes_flat),
            size: Size::default(),
            resize: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel
    }

    /// Puts the buttons in place at once.
    pub fn settle(&self, cx: &App) {
        self.folding.snap(!layout(cx).is_changes_flat);
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.was_flat = layout(cx).is_changes_flat;
        self.was_simple = is_simple(cx);
        let model: &RepoModel = self.model.read(cx);
        let changes: &[FileChange] = &model.status.changes;
        self.selected.retain(|path| model.change_of(path).is_some());

        let tree_of = |files: &[usize]| -> Vec<TreeRow> {
            match self.was_flat {
                true => flat_rows(files),
                false => tree_rows(changes, files, &|path| !self.collapsed.contains(path)),
            }
        };
        if self.was_simple {
            let every: Vec<usize> = (0..changes.len()).collect();
            self.rows = tree_of(&every).into_iter().map(|row| Row::Tree { row }).collect();
            cx.notify();
            return;
        }

        let mut files: Vec<Vec<usize>> = vec![Vec::new(); model.changelists.lists.len()];
        let mut unversioned: Vec<usize> = Vec::new();
        for (index, change) in changes.iter().enumerate() {
            match change.kind {
                ChangeKind::Untracked => unversioned.push(index),
                _ => files[model.list_of_change[index]].push(index),
            }
        }
        let mut rows: Vec<Row> = Vec::new();
        let mut push = |list: Option<usize>, key: String, files: Vec<usize>| {
            let tree: Vec<TreeRow> = if self.collapsed.contains(&key) { Vec::new() } else { tree_of(&files) };
            rows.push(Row::Section { list, files });
            rows.extend(tree.into_iter().map(|row| Row::Tree { row }));
        };
        for (index, files) in files.into_iter().enumerate() {
            push(Some(index), section_key(Some(&model.changelists.lists[index])), files);
        }
        if !unversioned.is_empty() {
            push(None, section_key(None), unversioned);
        }
        self.rows = rows;
        cx.notify();
    }

    fn toggle_directories(&mut self, is_open: bool, cx: &mut Context<Self>) {
        let directories: Vec<String> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Tree { row } => row.directory().map(str::to_owned),
                Row::Section { .. } => None,
            })
            .collect();
        if is_open {
            // sections keep their state, their keys start with two slashes
            self.collapsed.retain(|key| key.starts_with("//"));
        } else {
            self.collapsed.extend(directories);
        }
        self.rebuild(cx);
    }

    fn include(&self, paths: Vec<String>, is_included: bool, cx: &mut Context<Self>) {
        let inclusion: Inclusion = if is_included { Inclusion::All } else { Inclusion::None };
        self.model.update(cx, |model, cx| model.include(paths, &inclusion, cx));
    }

    fn selected_changes(&self, cx: &App) -> Vec<FileChange> {
        let changes: &[FileChange] = &self.model.read(cx).status.changes;
        changes.iter().filter(|change| self.selected.contains(&change.path)).cloned().collect()
    }

    /// Whether the commit that is running, if there is one, is pushed next.
    pub fn waiting(&self) -> Option<bool> {
        self.committing
    }

    fn keep_draft(&mut self, cx: &mut App) {
        self.drafting = None;
        let draft: String = match &self.amending {
            Some(amending) => amending.draft.clone(),
            None => self.message.read(cx).value().to_string(),
        };
        self.model.update(cx, |model, _| model.keep_draft(draft));
    }

    /// Why the last commit cannot take the changes, as far as the status tells.
    fn amend_refusal(&self, cx: &App) -> Option<&'static str> {
        let model: &RepoModel = self.model.read(cx);
        if !model.has_head() { return Some(tr("There is no commit yet")); }
        if let Some(reason) = model.in_progress() { return Some(tr(reason)); }
        let is_sent: bool = model.status.upstream.is_some() && model.status.ahead == 0;
        (is_sent && !is_expert(cx)).then(|| tr(PUSHED))
    }

    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        logs::action(format_args!("Amend is {}", if self.amending.is_some() { "off" } else { "on" }));
        if self.amending.is_some() { return self.stop_amending(window, cx); }
        let model: &RepoModel = self.model.read(cx);
        let Some(id) = model.snapshot.refs.head_target() else { return };
        let is_pushed: bool = model.is_pushed(&id);
        if is_pushed && !is_expert(cx) {
            return self.model.update(cx, |model, cx| model.notice(tr(PUSHED), true, cx));
        }
        self.keep_draft(cx);
        let draft: String = self.message.read(cx).value().to_string();
        self.amending = Some(Amending { id, is_pushed, draft: draft.clone() });
        if draft.trim().is_empty() {
            self.take_message(id, window, cx);
        }
        cx.notify();
    }

    fn stop_amending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(amending) = self.amending.take() else { return };
        self.message.update(cx, |message, cx| message.set_value(amending.draft, window, cx));
        cx.notify();
    }

    /// Writes the message of a commit in the field. `Ctrl+Z` brings back what was there.
    fn take_message(&self, id: ObjectId, window: &mut Window, cx: &mut Context<Self>) {
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let read: Task<Result<String>> = cx.background_executor().spawn(async move { rewrite::message(&workdir, id) });
        cx.spawn_in(window, async move |this, cx| {
            let message: Result<String> = read.await;
            let _ = this.update_in(cx, |this, window, cx| match message {
                Ok(text) => this.message.update(cx, |message, cx| message.replace_all(text, window, cx)),
                Err(error) => this.model.update(cx, |model, cx| model.fail(&error, true, cx)),
            });
        })
        .detach();
    }

    /// Box to amend, and the messages to take back.
    fn render_options(&self, cx: &mut Context<Self>) -> Div {
        let refusal: Option<&'static str> = self.amend_refusal(cx).filter(|_| self.amending.is_none());
        let is_on: bool = self.amending.is_some();
        let is_pushed: bool = self.amending.as_ref().is_some_and(|amending| amending.is_pushed);
        let color: Color = match () {
            () if refusal.is_some() => TEXT_FAINT,
            () if is_pushed => EXPERT,
            () => TEXT,
        };
        let label: Div = div().text_color(rgb(color)).child(tr("Amend the last commit"));
        let amend: Stateful<Div> = labelled_checkbox("amend", is_on, true, label)
            .ml(px(-8.))
            .tooltip(move |window, cx| match refusal {
                Some(reason) => Tooltip::new(reason).build(window, cx),
                None => tip(tr("Amend the last commit"), window, cx),
            })
            .when(refusal.is_none(), |amend| {
                amend.on_click(cx.listener(|this, _, window, cx| this.toggle_amend(window, cx)))
            });
        let panel: Entity<Self> = cx.entity();
        let messages = menu_button("last-messages", icon("rotate-ccw-clock", px(15.), rgb(TEXT_DIM)))
            .dropdown_menu(move |menu, _, cx| {
                let messages: Vec<(ObjectId, String)> = panel.read(cx).model.read(cx).snapshot.last_subjects(LAST_MESSAGES);
                if messages.is_empty() { return menu.label(tr("There is no commit yet")); }
                messages.into_iter().fold(menu.max_w(px(420.)), |menu, (id, subject)| {
                    let panel: Entity<Self> = panel.clone();
                    let entry: PopupMenuItem = PopupMenuItem::element(move |_, _| div().truncate().child(subject.clone()));
                    menu.item(entry.on_choose(move |_, window, cx| {
                        panel.update(cx, |panel, cx| panel.take_message(id, window, cx));
                    }))
                })
            });
        div().flex().flex_none().items_center().child(amend).child(div().flex_1()).child(explained(tr("Last messages"), messages))
    }

    pub fn commit(&mut self, then_push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message: String = self.message.read(cx).value().trim().to_owned();
        let model: &RepoModel = self.model.read(cx);
        let changes: Vec<(FileChange, Inclusion)> = included(model)
            .into_iter()
            .map(|change| (change.clone(), model.inclusion(&change.path).clone()))
            .collect();
        let amended: Option<(ObjectId, bool)> = self.amending.as_ref().map(|amending| (amending.id, amending.is_pushed));
        let has_nothing: bool = message.is_empty() || (changes.is_empty() && amended.is_none());
        if has_nothing || model.busy.is_some() || operation::has_conflicts(&model.status) { return; }
        // what the server loses, once the commit has another one in its place
        let push: Option<ForcePush> = amended.filter(|(_, is_pushed)| *is_pushed).and_then(|(id, _)| {
            let snapshot: &Snapshot = &model.snapshot;
            let commit: &Commit = snapshot.commit_at(snapshot.row_of(&id)?);
            let parent: Option<ObjectId> =
                commit.parents(&snapshot.extra_parents).first().map(|&parent| snapshot.commits[parent as usize].id);
            model.force_push_over(parent.as_ref())
        });
        let is_merging: bool = model.status.operation.is_some();
        let count: usize = changes.len();
        let committed: Vec<(FileChange, Inclusion)> = changes.clone();
        let job = move |workdir: &Path, git_dir: Option<&Path>| -> Result<()> {
            let mut request: CommitRequest<'_> = CommitRequest {
                message: &message,
                paths: Vec::new(),
                untracked: Vec::new(),
                unfollowed: Vec::new(),
                partial: Vec::new(),
                merging: is_merging,
                is_amending: amended.is_some(),
            };
            for (change, inclusion) in changes {
                if let Inclusion::Rows(selection) = inclusion {
                    request.partial.push((change, selection));
                    continue;
                }
                let on_disk = || workdir.join(&change.path).symlink_metadata();
                if change.kind == ChangeKind::Deleted && on_disk().is_ok_and(|file| !file.is_dir()) {
                    request.unfollowed.push(change.path);
                    continue;
                }
                if change.kind == ChangeKind::Untracked {
                    request.untracked.push(change.path.clone());
                }
                request.paths.extend(change.all_paths().cloned());
            }
            match amended.zip(git_dir) {
                Some(((id, is_pushed), git_dir)) => rewrite::amend(workdir, git_dir, &request, id, is_pushed),
                None => command::commit(workdir, &request),
            }
        };
        let success: String = text!("Committed {value}", value = count_label(count));
        let asker: Option<Asker> = Asker::last();
        let task: Task<bool> = self.model.update(cx, |model, cx| match amended {
            Some(_) => model.rewrite_with(
                later("Amending…"),
                Some(tr("The last commit has your changes")),
                move |workdir, git_dir| job(workdir, Some(git_dir)).map(|()| Outcome::Done),
                cx,
            ),
            None => model.execute(later("Committing…"), Some(success.into()), move |workdir| job(workdir, None), cx),
        });
        self.committing = Some(then_push);
        cx.spawn_in(window, async move |this, cx| {
            let is_done: bool = task.await;
            let _ = this.update(cx, |this, _| this.committing = None);
            if !is_done { return; }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(asker) = asker {
                    asker.answer(Cue::Done, cx);
                }
                this.model.update(cx, |model, cx| model.forget_committed(&committed, cx));
                // what was written before the amend was its message
                this.amending = None;
                this.message.update(cx, |message, cx| message.set_value("", window, cx));
                this.keep_draft(cx);
                if push.is_some() {
                    offer_force_push(&this.model, push, Task::ready(true), window, cx);
                } else if then_push {
                    ask_push(&this.model, None, Vec::new(), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves files to a changelist. Unversioned ones are added to Git first.
    fn move_to(&mut self, paths: &[String], list: &str, cx: &mut Context<Self>) {
        let paths: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
        let changes: Vec<&FileChange> =
            self.model.read(cx).status.changes.iter().filter(|change| paths.contains(change.path.as_str())).collect();
        let edits: Vec<Edit> = changes
            .iter()
            .map(|change| Edit::Move { change: ListedChange::from(*change), list: list.to_owned() })
            .collect();
        if edits.is_empty() { return; }
        let untracked: Vec<String> = untracked(changes.into_iter());
        if untracked.is_empty() {
            self.model.update(cx, |model, cx| model.edit_changelists(&edits, cx));
            return;
        }
        let task: Task<bool> = self.add(untracked, cx);
        let model: Entity<RepoModel> = self.model.clone();
        cx.spawn(async move |_, cx| {
            if task.await {
                model.update(cx, |model, cx| model.edit_changelists(&edits, cx));
            }
        })
        .detach();
    }

    fn add(&self, paths: Vec<String>, cx: &mut Context<Self>) -> Task<bool> {
        let job = move |workdir: &Path| command::run_on_paths(workdir, &["add"], &paths);
        self.model.update(cx, |model, cx| model.execute(later("Adding…"), None, job, cx))
    }

    fn section_changes(&self, list: Option<usize>, cx: &App) -> Vec<FileChange> {
        let changes: &[FileChange] = &self.model.read(cx).status.changes;
        self.rows
            .iter()
            .find_map(|row| match row {
                Row::Section { list: other, files } if *other == list => Some(files),
                _ => None,
            })
            .into_iter()
            .flatten()
            .filter_map(|&file| changes.get(file).cloned())
            .collect()
    }

    fn click_file(&mut self, index: usize, file: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let Some(change) = model.status.changes.get(file).cloned() else { return };
        let modifiers: gpui::Modifiers = event.modifiers();
        logs::action(format_args!("{} the changes of {}", clicks(event.click_count()), change.path));
        if modifiers.shift {
            self.select_up_to(index, cx);
        } else if modifiers.secondary(cx) {
            if !self.selected.remove(&change.path) {
                self.selected.insert(change.path.clone());
            }
            self.anchor = Some(index);
        } else {
            self.selected = FxHashSet::from_iter([change.path.clone()]);
            self.anchor = Some(index);
            self.show_diff(change, cx);
        }
        cx.notify();
    }

    /// Selects every file between the last row clicked and this one.
    fn select_up_to(&mut self, index: usize, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let anchor: usize = self.anchor.unwrap_or(index).min(self.rows.len() - 1);
        let mut selected: FxHashSet<String> = FxHashSet::default();
        for row in anchor.min(index)..=anchor.max(index) {
            let Row::Tree { row: TreeRow { node, .. } } = &self.rows[row] else { continue };
            match node {
                Node::File { index } => selected.extend(model.status.changes.get(*index).map(|change| change.path.clone())),
                // the files of an open one have their own rows, unless the selection ends there
                Node::Directory { path, .. } if self.collapsed.contains(path) || (row == index && index >= anchor) => {
                    selected.extend(self.files_under(row, path, model).into_iter().map(|change| change.path.clone()));
                }
                Node::Directory { .. } => {}
            }
        }
        self.selected = selected;
        cx.notify();
    }

    /// Files of a directory, in the changelist that its row is in when they are shown.
    fn files_under<'a>(&self, row: usize, directory: &str, model: &'a RepoModel) -> Vec<&'a FileChange> {
        let changes: &[FileChange] = &model.status.changes;
        let section: Option<&Vec<usize>> = self.rows[..row].iter().rev().find_map(|row| match row {
            Row::Section { files, .. } => Some(files),
            Row::Tree { .. } => None,
        });
        let is_inside = |change: &&FileChange| change.path.starts_with(directory);
        match section {
            Some(files) => files.iter().filter_map(|&file| changes.get(file)).filter(is_inside).collect(),
            None => changes.iter().filter(is_inside).collect(),
        }
    }

    fn click_directory(&mut self, index: usize, path: &str, event: &ClickEvent, cx: &mut Context<Self>) {
        logs::action(format_args!("{} the changes of {path}", clicks(event.click_count())));
        let modifiers: gpui::Modifiers = event.modifiers();
        if modifiers.shift { return self.select_up_to(index, cx); }
        if modifiers.secondary(cx) {
            let files: Vec<String> =
                self.files_under(index, path, self.model.read(cx)).into_iter().map(|change| change.path.clone()).collect();
            if files.iter().all(|file| self.selected.contains(file)) {
                self.selected.retain(|selected| !files.contains(selected));
            } else {
                self.selected.extend(files);
            }
            self.anchor = Some(index);
            cx.notify();
            return;
        }
        self.toggle(index, path, cx);
    }

    /// Opens or closes what a row holds.
    fn toggle(&mut self, row: usize, key: &str, cx: &mut Context<Self>) {
        let is_open: bool = self.collapsed.remove(key);
        if !is_open {
            self.collapsed.insert(key.to_owned());
        }
        let before: usize = self.rows.len();
        self.unfold.turn(row, is_open, cx);
        self.rebuild(cx);
        self.unfold.follow(before, self.rows.len());
    }

    /// A directory is once all of its files are. An open one with the only file selected looks like more than what it is.
    fn is_selected(&self, index: usize, model: &RepoModel) -> bool {
        if self.selected.is_empty() { return false; }
        match self.rows.get(index) {
            Some(Row::Tree { row: TreeRow { node: Node::File { index }, .. } }) => {
                model.status.changes.get(*index).is_some_and(|change| self.selected.contains(&change.path))
            }
            Some(Row::Tree { row: TreeRow { node: Node::Directory { path, count, .. }, .. } }) => {
                *count <= self.selected.len()
                    && (self.selected.len() > 1 || self.collapsed.contains(path))
                    && self.files_under(index, path, model).iter().all(|change| self.selected.contains(&change.path))
            }
            _ => false,
        }
    }

    fn show_diff(&self, change: FileChange, cx: &mut Context<Self>) {
        self.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(Document::Diff { source: DiffSource::Worktree, change })));
    }

    /// Asks which files to roll back among all of them, starting with some selected.
    fn rollback(&mut self, selected: Vec<FileChange>, window: &mut Window, cx: &mut Context<Self>) {
        let model: Entity<RepoModel> = self.model.clone();
        let entries: Vec<Entry> = tracked(&model.read(cx).status.changes).map(Entry::from).collect();
        if entries.is_empty() { return; }
        FilePicker::new(Files::Listed(entries), tr("Rollback"))
            .message(tr("The selected files go back to the last commit. Your versions go to the recycle bin, and new files stay."))
            .selected(selected.into_iter().map(|change| change.path).collect())
            .danger()
            .open(tr("Rollback changes"), window, cx, move |selection, _, cx| {
                model.update(cx, |model, cx| {
                    let changes: Vec<FileChange> =
                        selection.files.iter().filter_map(|path| model.change_of(path)).cloned().collect();
                    model.execute(later("Rolling back…"), None, move |workdir| roll_back(workdir, &changes), cx).detach();
                });
            });
    }

    /// Asks for files of the other changelists to move to this one.
    fn gather(&mut self, list: &Changelist, window: &mut Window, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let is_elsewhere = |index: usize, change: &FileChange| {
            let current: Option<&Changelist> = model.changelists.lists.get(model.list_of_change[index]);
            change.kind == ChangeKind::Untracked || current.is_some_and(|current| current.id != list.id)
        };
        let entries: Vec<Entry> = model
            .status
            .changes
            .iter()
            .enumerate()
            .filter(|(index, change)| is_elsewhere(*index, change))
            .map(|(_, change)| Entry::from(change))
            .collect();
        let panel: Entity<Self> = cx.entity();
        let id: String = list.id.clone();
        FilePicker::new(Files::Listed(entries), tr("Move")).open(
            text!("Move files to {value}", value = list.name),
            window,
            cx,
            move |selection, _, cx| panel.update(cx, |panel, cx| panel.move_to(&selection.files, &id, cx)),
        );
    }

    fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model: Entity<RepoModel> = self.model.clone();
        let entries: Vec<Entry> = stashable(&model.read(cx).status.changes).map(Entry::from).collect();
        if entries.is_empty() { return; }
        let picked: Vec<FileChange> = self.selected_changes(cx);
        let mut selected: Vec<String> = stashable(&picked).map(|change| change.path.clone()).collect();
        if selected.is_empty() {
            selected = entries.iter().map(|entry| entry.path.clone()).collect();
        }
        FilePicker::new(Files::Listed(entries), tr("Stash"))
            .message(tr("The selected files go back to the last commit, and their changes to a stash. Find it in the branches panel."))
            .field(tr("Message (optional)"))
            .selected(selected)
            .open(tr("Stash changes"), window, cx, move |selection, _, cx| {
                model.update(cx, |model, cx| {
                    let chosen: FxHashSet<&String> = selection.files.iter().collect();
                    let is_chosen = |change: &&FileChange| chosen.contains(&change.path);
                    let changes: Vec<FileChange> =
                        stashable(&model.status.changes).filter(is_chosen).cloned().collect();
                    let message: String = selection.text;
                    model.execute(STASHING, None, move |workdir| stash::push(workdir, &changes, &message), cx).detach();
                });
            });
    }

    fn new_changelist(&mut self, moved: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let panel: Entity<Self> = cx.entity();
        prompt::open(Prompt::new(tr("New changelist"), tr("Create")).input(tr("Name"), ""), window, cx, move |name, _, cx| {
            let edit: Edit = changelists::create(&name);
            let id: String = match &edit {
                Edit::Create { id, .. } => id.clone(),
                _ => return,
            };
            panel.update(cx, |panel, cx| {
                panel.model.update(cx, |model, cx| model.edit_changelists(&[edit], cx));
                panel.move_to(&moved, &id, cx);
            });
        });
    }

    fn render_section(&self, index: usize, list: Option<usize>, files: &[usize], cx: &mut Context<Self>) -> AnyElement {
        let model: &RepoModel = self.model.read(cx);
        let changelist: Option<&Changelist> = list.and_then(|list| model.changelists.lists.get(list));
        let key: String = section_key(changelist);
        let name: String = changelist.map_or_else(|| tr("Unversioned files").to_owned(), |list| list.name.clone());
        let label: String = name.clone();
        let is_active: bool = changelist.is_some_and(|list| list.is_active);
        let is_open: bool = !self.collapsed.contains(&key);
        let changes: Vec<&FileChange> = files.iter().filter_map(|&file| model.status.changes.get(file)).collect();
        let (is_any, is_all): (bool, bool) = included_among(model, &changes);
        let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
        let count: usize = paths.len();
        let is_context: bool = self.context == Some(MenuTarget::Section(list));
        let target: Option<String> = changelist.map(|list| list.id.clone());
        div()
            .id(index)
            .flex()
            .items_center()
            .h(TREE_ROW_HEIGHT)
            .w_full()
            .px(px(6.))
            .gap(px(6.))
            .rounded(px(5.))
            .when(is_context, |row| row.bg(rgb(SELECTION)))
            .when(!is_context, |row| row.hover(|style| style.bg(rgb(HOVER))))
            .child(if count > 0 { self.unfold.chevron(index, is_open).into_any_element() } else { div().w(px(14.)).into_any_element() })
            .when(count > 0, |row| {
                row.child(checkbox(("section", index), is_any, !is_all).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.include(paths.clone(), !is_all, cx);
                    },
                )))
            })
            .child(
                div()
                    .truncate()
                    .when(is_active, |label| label.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(name),
            )
            .when(count > 0, |row| row.child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(count_label(count))))
            .on_click(cx.listener(move |this, _, _, cx| {
                logs::action(format_args!("Click on the changelist {key}"));
                this.context = Some(MenuTarget::Section(list));
                this.selected.clear();
                this.toggle(index, &key, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                logs::action(format_args!("Right click on the changelist {list:?}"));
                this.context = Some(MenuTarget::Section(list));
                this.selected.clear();
                cx.notify();
            }))
            .when_some(list.zip(target), |row, (position, target)| {
                let dragged: DraggedList = DraggedList { id: target.clone(), index: position };
                let place: String = target.clone();
                row.drag_over::<DraggedFiles>(|style, _, _, _| style.bg(rgb(SELECTION)))
                    .on_drop(cx.listener(move |this, files: &DraggedFiles, _, cx| this.move_to(&files.0, &target, cx)))
                    .on_drag(dragged, move |_, _, _, cx| cx.new(|_| dragged_label(label.clone())))
                    // the line tells on which side the list lands
                    .drag_over::<DraggedList>(move |style, moved, _, _| match moved.index.cmp(&position) {
                        Ordering::Less => style.border_b_2().border_color(rgb(ACCENT_HOVER)),
                        Ordering::Equal => style,
                        Ordering::Greater => style.border_t_2().border_color(rgb(ACCENT_HOVER)),
                    })
                    .on_drop(cx.listener(move |this, moved: &DraggedList, _, cx| {
                        this.model.update(cx, |model, cx| model.move_changelist(&moved.id, &place, cx));
                    }))
            })
            .into_any_element()
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count: usize = self.rows.len();
        self.unfold.draw(range, count, TREE_ROW_HEIGHT, window, |range| self.draw_rows(range, cx))
    }

    fn draw_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|index| Some((index, self.rows.get(index)?.clone())))
            .map(|(index, row)| match row {
                Row::Section { list, files } => self.render_section(index, list, &files, cx),
                Row::Tree { row } => self.render_tree_row(index, row, cx),
            })
            .collect()
    }

    fn render_tree_row(&self, index: usize, row: TreeRow, cx: &mut Context<Self>) -> AnyElement {
        let model: &RepoModel = self.model.read(cx);
        let is_selected: bool = self.is_selected(index, model);
        let base: Stateful<Div> = div()
            .id(index)
            .flex()
            .items_center()
            .h(TREE_ROW_HEIGHT)
            .w_full()
            // under the title of its changelist, when there is one
            .pl(px(if self.was_simple { 6. } else { 22. } + 16. * row.depth as f32))
            .pr(px(8.))
            .gap(px(6.))
            .rounded(px(5.))
            .map(|row| match is_selected {
                true => selected_row(row, index > 0 && self.is_selected(index - 1, model), self.is_selected(index + 1, model)),
                false => row.hover(|style| style.bg(rgb(HOVER))),
            });
        match row.node {
            Node::Directory { path, label, count } => {
                let is_open: bool = !self.collapsed.contains(&path);
                let inside: Vec<&FileChange> = self.files_under(index, &path, model);
                let (is_any, is_all): (bool, bool) = included_among(model, &inside);
                let paths: Vec<String> = inside.iter().map(|change| change.path.clone()).collect();
                let files: Vec<String> = paths.clone();
                let dragged: Vec<String> = if is_selected { self.selected.iter().cloned().collect() } else { paths.clone() };
                let workdir: PathBuf = model.workdir.clone();
                base.child(self.unfold.chevron(index, is_open))
                    .child(checkbox(("directory", index), is_any, !is_all).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.include(paths.clone(), !is_all, cx);
                        },
                    )))
                    .child(icon("folder", px(14.), rgb(FOLDER)))
                    .child(div().truncate().child(label))
                    .child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(count_label(count)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| this.click_directory(index, &path, event, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        logs::action(format_args!("Right click on the changes of {} files", files.len()));
                        this.context = Some(MenuTarget::Files);
                        if !files.iter().all(|file| this.selected.contains(file)) {
                            this.selected = files.iter().cloned().collect();
                        }
                        cx.notify();
                    }))
                    .on_drag(DraggedFiles(dragged), move |files, _, window, cx| carry(files, &workdir, window, cx))
                    .into_any_element()
            }
            Node::File { index: file } => {
                let Some(change) = model.status.changes.get(file) else { return base.into_any_element() };
                let inclusion: &Inclusion = model.inclusion(&change.path);
                let (is_any, is_all): (bool, bool) = (*inclusion != Inclusion::None, *inclusion == Inclusion::All);
                let path: String = change.path.clone();
                let context_path: String = change.path.clone();
                let workdir: PathBuf = model.workdir.clone();
                let dragged: Vec<String> =
                    if is_selected { self.selected.iter().cloned().collect() } else { vec![change.path.clone()] };
                base.child(div().flex_none().w(px(14.)))
                    .child(checkbox(("file", index), is_any, !is_all).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let paths: Vec<String> = if this.selected.contains(&path) {
                            this.selected.iter().cloned().collect()
                        } else {
                            vec![path.clone()]
                        };
                        this.include(paths, !is_all, cx);
                    })))
                    .child(change_icon(change))
                    .child(file_label(change, cx))
                    .child(secondary_label(change, self.was_flat))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.context = Some(MenuTarget::Files);
                        this.click_file(index, file, event, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        logs::action(format_args!("Right click on the changes of {context_path}"));
                        this.context = Some(MenuTarget::Files);
                        if !this.selected.contains(&context_path) {
                            this.selected = FxHashSet::from_iter([context_path.clone()]);
                        }
                        cx.notify();
                    }))
                    .on_drag(DraggedFiles(dragged), move |files, _, window, cx| carry(files, &workdir, window, cx))
                    .into_any_element()
            }
        }
    }

    /// Box of every file, for the interface that shows no changelist to check at once.
    fn render_pick_all(&self, cx: &mut Context<Self>) -> Option<Div> {
        let model: &RepoModel = self.model.read(cx);
        // a repository inside of this one is only committed on purpose
        let changes: Vec<&FileChange> =
            model.status.changes.iter().filter(|change| change.is_committable() && !change.is_repository()).collect();
        if changes.is_empty() { return None; }
        let (is_any, is_all): (bool, bool) = included_among(model, &changes);
        let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
        let name: &str = if is_all { tr("Leave every file out of the commit") } else { tr("Put every file in the commit") };
        let every: Stateful<Div> = labelled_checkbox("pick-all", is_any, is_all, tr("All files"))
            .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.include(paths.clone(), !is_all, cx)));
        Some(div().flex().items_center().child(separator()).child(every))
    }

    /// What the changelists are shared with, and the color telling how it goes.
    fn link(&self, cx: &App) -> Option<(String, Color)> {
        let model: &RepoModel = self.model.read(cx);
        let is_waiting: bool = model.changelists.pending > 0;
        let text: String = match model.changelists.source {
            Source::Own => return None,
            Source::Linked => {
                let ide: &str = model.changelists.live.as_ref().map_or(tr("your IDE"), |live| &live.ide);
                return Some((text!("Changelists and checked files are live with {ide}", ide), GREEN));
            }
            Source::IdeOpen if is_waiting => tr("Changelist edits will reach your JetBrains IDE once it closes this project").into(),
            Source::IdeOpen => tr("Changelists follow your open JetBrains IDE").into(),
            _ => tr("Changelists are shared with your JetBrains IDE").into(),
        };
        Some((text, if is_waiting { YELLOW } else { TEXT_FAINT }))
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let model: &RepoModel = self.model.read(cx);
        let has_tracked: bool = tracked(&model.status.changes).next().is_some();
        let is_clean: bool = model.has_status && model.status.changes.is_empty();
        let stash_refusal: Option<&'static str> =
            model.in_progress().or(is_clean.then_some(tr("There is nothing to stash")));
        let bar: Div = toolbar()
            .child(refresh_button("refresh-changes", &self.motion, &self.model))
            .child(icon_button("rollback", "undo-2", if has_tracked { tr("Rollback") } else { tr(NOTHING_TO_ROLL_BACK) }, has_tracked).on_click(cx.listener(
                |this, _, window, cx| this.rollback(this.selected_changes(cx), window, cx),
            )));
        if is_simple(cx) { return bar.children(self.render_pick_all(cx)); }
        let stash_name: &str = stash_refusal.unwrap_or(tr("Stash changes"));
        let stash: Stateful<Div> = match self.stashing.is_on() {
            true => drawn_button("stash", self.stashing.draw(&STASH, px(15.), rgb(TEXT)), stash_name, false),
            false => icon_button("stash", "archive", stash_name, stash_refusal.is_none()),
        };
        bar.child(
            stash
                .when(stash_refusal.is_none(), |button| {
                    button.on_click(cx.listener(|this, _, window, cx| this.stash(window, cx)))
                }),
        )
        .child(
            icon_button("new-changelist", "list-plus", tr("New changelist"), true)
                .on_click(cx.listener(|this, _, window, cx| this.new_changelist(Vec::new(), window, cx))),
        )
        .child(patch_menu(self.selected_changes(cx), &self.model))
        .child(separator())
        .child(toggle_button("group-changes", "folder-tree", tr("Group by directory"), !self.was_flat).on_click(
            |_, _, cx| update_layout(cx, |layout| layout.is_changes_flat = !layout.is_changes_flat),
        ))
        .children(tucked(self.folding.toward(!self.was_flat, window, cx), [
            icon_button("expand-changes", "chevrons-up-down", tr("Expand all"), true)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_directories(true, cx))),
            icon_button("collapse-changes", "chevrons-down-up", tr("Collapse all"), true)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_directories(false, cx))),
        ]))
        .children(self.link(cx).map(|(text, color)| {
            div().flex().flex_1().justify_end().child(
                div()
                    .id("ide-link")
                    .flex()
                    .size(CONTROL_HEIGHT)
                    .items_center()
                    .justify_center()
                    .child(icon("link", px(15.), rgb(color)))
                    .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx)),
            )
        }))
    }

    /// Offers the submodules that Git left empty.
    fn render_missing(&self, cx: &mut Context<Self>) -> Option<Div> {
        let model: &RepoModel = self.model.read(cx);
        let missing: &[String] = &model.missing_submodules;
        if missing.is_empty() || self.is_missing_hidden { return None; }
        let names: SharedString = missing.join("\n").into();
        let text: String = counted(missing.len(), "1 submodule is missing", "{count} submodules are missing");
        let bar: Div = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .bg(rgba(BLUE_TINT))
            .child(icon("folder-git-2", px(15.), rgb(LINK)))
            .child(
                div()
                    .id("missing-submodules")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(text)
                    .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx)),
            )
            .child(
                button("clone-submodules", tr("Clone"))
                    .outline()
                    .disabled(model.busy.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, RepoModel::download_submodules))),
            )
            .child(close_button("hide-missing").on_click(cx.listener(|this, _, _, cx| {
                this.is_missing_hidden = true;
                cx.notify();
            })));
        Some(bar)
    }

    fn render_operation(&self, operation: Operation, cx: &mut Context<Self>) -> impl IntoElement {
        let name: &str = operation.name();
        let has_conflicts: bool = operation::has_conflicts(&self.model.read(cx).status);
        let is_editing: bool = self.model.read(cx).status.is_editing;
        let text: String = if has_conflicts {
            text!("{name} conflicts", name)
        } else if is_editing {
            tr("Your changes will go in this commit").to_owned()
        } else {
            text!("{name} in progress", name)
        };
        let main: TextButton = match has_conflicts {
            true => button("resolve", tr("Resolve"))
                .outline()
                .on_click(cx.listener(|this, _, _, cx| operation::resolve(&this.model, cx))),
            false => button("continue", tr("Continue"))
                .outline()
                .on_click(cx.listener(move |this, _, _, cx| operation::proceed(&this.model, operation, cx))),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .bg(rgb(WARNING))
            .child(match has_conflicts {
                true => beating("conflicts", icon("triangle-alert", px(15.), rgb(YELLOW))),
                false => icon("triangle-alert", px(15.), rgb(YELLOW)).into_any_element(),
            })
            .child(div().flex_1().min_w_0().when(!is_editing, |line| line.truncate()).child(text))
            .child(main)
            .child(button("abort", tr("Abort")).outline().on_click(
                cx.listener(move |this, _, window, cx| operation::ask_abort(&this.model, operation, window, cx)),
            ))
    }
}

/// Entry that opens a submodule as a repository of its own.
fn submodule_entry(model: &Entity<RepoModel>, path: &str, cx: &App) -> PopupMenuItem {
    let folder: PathBuf = native_path(&model.read(cx).workdir, path);
    let is_there: bool = folder.join(".git").exists();
    let model: Entity<RepoModel> = model.clone();
    PopupMenuItem::new(tr("Open the submodule"))
        .on_choose(move |_, _, cx| model.update(cx, |_, cx| cx.emit(ModelEvent::OpenRepository(folder.clone()))))
        .unless((!is_there).then_some(NOT_ON_DISK))
}

fn carry(files: &DraggedFiles, workdir: &Path, window: &mut Window, cx: &mut App) -> Entity<DraggedLabel> {
    let documents: Vec<Document> = files.0.iter().map(|path| Document::File { path: path.clone() }).collect();
    drops::carry(documents, workdir.to_owned(), window, cx);
    let label: String = count_label(files.0.len());
    cx.new(|_| dragged_label(label))
}

fn included(model: &RepoModel) -> Vec<&FileChange> {
    model.status.changes.iter().filter(|change| *model.inclusion(&change.path) != Inclusion::None).collect()
}

/// Whether some, then all of the changes are committed.
fn included_among(model: &RepoModel, changes: &[&FileChange]) -> (bool, bool) {
    let mut inclusions = changes.iter().map(|change| model.inclusion(&change.path));
    let is_all: bool = inclusions.clone().all(|inclusion| *inclusion == Inclusion::All);
    (inclusions.any(|inclusion| *inclusion != Inclusion::None), is_all)
}

fn untracked<'a>(changes: impl Iterator<Item = &'a FileChange>) -> Vec<String> {
    changes.filter(|change| change.kind == ChangeKind::Untracked).map(|change| change.path.clone()).collect()
}

fn section_key(list: Option<&Changelist>) -> String {
    list.map_or_else(|| "//unversioned".to_owned(), |list| format!("//{}", list.id))
}

/// Entries about all of the changes at once.
pub fn everything_entries(menu: PopupMenu, model: &Entity<RepoModel>, cx: &App) -> PopupMenu {
    let changes: &[FileChange] = &model.read(cx).status.changes;
    let has_tracked: bool = tracked(changes).next().is_some();
    let has_new: bool = new_files(changes).next().is_some();
    let entry = |label: &'static str, refusal: Option<&'static str>, ask: fn(&Entity<RepoModel>, &mut Window, &mut App)| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::destructive(label).on_choose(move |_, window, cx| ask(&model, window, cx)).unless(refusal)
    };
    menu.item(entry(tr("Rollback"), (!has_tracked).then_some(NOTHING_TO_ROLL_BACK), ask_roll_back_all))
        .item(entry(tr("Delete new files"), (!has_new).then_some(NO_NEW_FILE), ask_delete_new))
}

/// Asks before every local modification is lost.
fn ask_roll_back_all(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let prompt: Prompt = Prompt::new(tr("Roll back every change?"), tr("Rollback"))
        .message(
            tr("All files go back to the last commit. Your versions go to the recycle bin, and new files stay."),
        )
        .danger();
    let model: Entity<RepoModel> = model.clone();
    prompt::open(prompt, window, cx, move |_, _, cx| {
        model.update(cx, |model, cx| {
            let changes: Vec<FileChange> = tracked(&model.status.changes).cloned().collect();
            model.execute(later("Rolling back…"), None, move |workdir| roll_back(workdir, &changes), cx).detach();
        });
    });
}

/// Asks which new files to delete, starting with all of them.
fn ask_delete_new(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let entries: Vec<Entry> = new_files(&model.read(cx).status.changes).map(Entry::from).collect();
    if entries.is_empty() { return; }
    let paths: Vec<String> = entries.iter().map(|entry| entry.path.clone()).collect();
    let model: Entity<RepoModel> = model.clone();
    FilePicker::new(Files::Listed(entries), tr("Delete"))
        .message(tr("The selected files go to the recycle bin. They are in no commit: Git cannot bring them back."))
        .selected(paths)
        .danger()
        .open(tr("Delete new files"), window, cx, move |selection, _, cx| {
            model.update(cx, |model, cx| {
                // one can have been added to Git meanwhile
                let selected: FxHashSet<&String> = selection.files.iter().collect();
                let paths: Vec<String> = new_files(&model.status.changes)
                    .filter(|change| selected.contains(&change.path))
                    .map(|change| change.path.clone())
                    .collect();
                model.delete_files(paths, cx);
            });
        });
}

fn ask_delete_files(model: &Entity<RepoModel>, paths: &[String], window: &mut Window, cx: &mut App) {
    let (title, message): (String, &str) = match paths {
        [path] => (text!("Delete {value}?", value = split_path(path).1), tr("This file goes to the recycle bin.")),
        _ => (text!("Delete {value}?", value = count_label(paths.len())), tr("These files go to the recycle bin.")),
    };
    let (model, paths): (Entity<RepoModel>, Vec<String>) = (model.clone(), paths.to_vec());
    prompt::open(Prompt::new(title, tr("Delete")).message(message).danger(), window, cx, move |_, _, cx| {
        model.update(cx, |model, cx| model.delete_files(paths.clone(), cx));
    });
}

/// Git leaves the repositories inside of this one out of its stashes.
fn stashable(changes: &[FileChange]) -> impl Iterator<Item = &FileChange> {
    changes.iter().filter(|change| change.submodule.is_none() && !change.is_repository())
}

/// Files that Git does not know. Repositories inside of this one are listed too, as folders: they are left alone.
pub fn new_files(changes: &[FileChange]) -> impl Iterator<Item = &FileChange> {
    changes.iter().filter(|change| change.kind == ChangeKind::Untracked && !change.is_repository())
}

/// Changes that a rollback can undo. The ones inside of a submodule belong to it.
pub fn tracked(changes: &[FileChange]) -> impl Iterator<Item = &FileChange> {
    changes.iter().filter(|change| change.kind != ChangeKind::Untracked && change.is_committable())
}

/// Sends the versions on the disk to the recycle bin, before Git writes over them without keeping anything.
pub fn keep_copies(workdir: &Path, changes: &[FileChange]) -> Result<()> {
    let files: Vec<PathBuf> = changes
        .iter()
        .filter(|change| matches!(change.kind, ChangeKind::Modified | ChangeKind::Conflicted | ChangeKind::Renamed))
        .map(|change| workdir.join(&change.path))
        // the bin wants the separators of Windows, and a link or a repository inside of this one has nothing to keep
        .filter_map(|path| Some(path.components().collect()).filter(|path: &PathBuf| is_plain_file(path)))
        .collect();
    shell::recycle(&files).context(later("Your versions could not be kept in the recycle bin: nothing was rolled back"))
}

fn is_plain_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn roll_back(workdir: &Path, changes: &[FileChange]) -> Result<()> {
    keep_copies(workdir, changes)?;
    let paths = |kinds: &[ChangeKind]| -> Vec<String> {
        changes.iter().filter(|change| kinds.contains(&change.kind)).map(|change| change.path.clone()).collect()
    };
    let renamed: Vec<String> = paths(&[ChangeKind::Renamed]);
    let mut restored: Vec<String> = paths(&[ChangeKind::Modified, ChangeKind::Deleted, ChangeKind::Conflicted]);
    restored.extend(changes.iter().filter_map(|change| change.old_path.clone()));
    command::run_on_paths(workdir, &["rm", "--cached", "--quiet", "--force"], &paths(&[ChangeKind::Added]))?;
    command::run_on_paths(workdir, &["rm", "--quiet", "--force"], &renamed)?;
    command::run_on_paths(workdir, &["restore", "--source=HEAD", "--staged", "--worktree"], &restored)?;
    // git only restores what this repository knows about them
    let modules = changes.iter().filter(|change| change.submodule.is_some() && change.kind != ChangeKind::Added);
    submodules::put_back(workdir, &modules.map(|change| change.path.clone()).collect::<Vec<String>>())
}

/// Asks before Git stops following files that are in a commit: they only are ignored then.
fn add_to_ignore(model: &Entity<RepoModel>, changes: &[FileChange], window: &mut Window, cx: &mut App) {
    let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    let followed: Vec<String> = tracked(changes).map(|change| change.path.clone()).collect();
    let ignoring = |model: &Entity<RepoModel>, unfollowed: Vec<String>| {
        let (model, paths): (Entity<RepoModel>, Vec<String>) = (model.clone(), paths.clone());
        move |cx: &mut App| {
            let (paths, unfollowed): (Vec<String>, Vec<String>) = (paths.clone(), unfollowed.clone());
            model.update(cx, |model, cx| {
                model.execute(later("Ignoring…"), None, move |workdir| ignore(workdir, &paths, &unfollowed), cx).detach();
            });
        }
    };
    let committed: Vec<&FileChange> = tracked(changes).filter(|change| change.kind != ChangeKind::Added).collect();
    let (name, stays, them): (String, &str, &str) = match committed.as_slice() {
        [] => return ignoring(model, followed)(cx),
        [change] => (change.file_name().to_owned(), tr("It stays"), tr("it")),
        _ => (count_label(committed.len()), tr("They stay"), tr("them")),
    };
    let stop = ignoring(model, followed);
    let only_edit = ignoring(model, Vec::new());
    let prompt: Prompt = Prompt::new(text!("Stop versioning {name}?", name), tr("Stop versioning"))
        .message(text!(
            "Git only ignores what is not versioned. {stays} on your disk, but the next commit removes {them} from the \
             repository, and from the disk of everyone who pulls that commit.", stays, them))
        .alternative(tr("Only edit .gitignore"), move |_, _, cx| only_edit(cx));
    prompt::open(prompt, window, cx, move |_, _, cx| stop(cx));
}

fn files_menu(
    menu: PopupMenu,
    panel: &Entity<CommitPanel>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let changes: Vec<FileChange> = panel.read(cx).selected_changes(cx);
    let Some(first) = changes.first().cloned() else { return menu.label(tr("Select a file")) };
    let model: Entity<RepoModel> = panel.read(cx).model.clone();
    let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();

    let show: PopupMenuItem = {
        let panel: Entity<CommitPanel> = panel.clone();
        let is_merged: bool = first.kind == ChangeKind::Conflicted && appearance(cx).conflicts == ConflictView::Panes;
        PopupMenuItem::new(if is_merged { tr("Resolve conflicts") } else { tr("Show diff") }).on_choose(move |_, _, cx| {
            let change: FileChange = first.clone();
            panel.update(cx, |panel, cx| panel.show_diff(change, cx));
        })
    };
    let mut menu: PopupMenu = menu.item(show);
    if let [FileChange { path, submodule: Some(_), .. }] = changes.as_slice() {
        menu = menu.item(submodule_entry(&model, path, cx));
    }
    let conflicts: Vec<String> = changes
        .iter()
        .filter(|change| change.kind == ChangeKind::Conflicted)
        .map(|change| change.path.clone())
        .collect();
    if !conflicts.is_empty() {
        let accept = |label: &'static str, is_yours: bool| {
            let (model, conflicts): (Entity<RepoModel>, Vec<String>) = (model.clone(), conflicts.clone());
            PopupMenuItem::new(label).on_choose(move |_, _, cx| {
                model.update(cx, |model, cx| model.accept_side(conflicts.clone(), is_yours, cx));
            })
        };
        let mark: PopupMenuItem = {
            let (model, conflicts): (Entity<RepoModel>, Vec<String>) = (model.clone(), conflicts.clone());
            PopupMenuItem::new(tr("Mark as resolved")).on_choose(move |_, _, cx| {
                let paths: Vec<String> = conflicts.clone();
                let job = move |workdir: &Path| command::run_on_paths(workdir, &["add", "--all"], &paths);
                model.update(cx, |model, cx| model.execute(later("Resolving…"), None, job, cx).detach());
            })
        };
        menu = menu
            .separator()
            .item(accept(tr("Accept yours"), true))
            .item(accept(tr("Accept theirs"), false))
            .item(mark)
            .separator();
    }
    if new_files(&changes).count() == changes.len() {
        let (model, paths): (Entity<RepoModel>, Vec<String>) = (model.clone(), paths.clone());
        menu = menu
            .item(PopupMenuItem::destructive(tr("Delete")).on_choose(move |_, window, cx| ask_delete_files(&model, &paths, window, cx)));
    }
    menu = changes_actions(menu, panel, changes.clone(), None, window, cx);
    let has_submodule: bool = changes.iter().any(|change| change.submodule.is_some());
    if conflicts.is_empty() && !has_submodule && !is_simple(cx) {
        let model: Entity<RepoModel> = model.clone();
        menu = menu.item(
            PopupMenuItem::new(tr("Add to .gitignore"))
                .on_choose(move |_, window, cx| add_to_ignore(&model, &changes, window, cx)),
        );
    }
    path_menus(menu.separator(), &model, paths, window, cx)
}

/// Entries shared by files and by whole changelists. `current` is left out of the places to move to.
fn changes_actions(
    menu: PopupMenu,
    panel: &Entity<CommitPanel>,
    changes: Vec<FileChange>,
    current: Option<&str>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    if changes.is_empty() { return menu; }
    // saved as a whole
    let name: Option<String> = current.and_then(|id| {
        let lists: &[Changelist] = &panel.read(cx).model.read(cx).changelists.lists;
        lists.iter().find(|list| list.id == id).map(|list| list.name.clone())
    });
    let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    let has_tracked: bool = tracked(&changes).next().is_some();
    let lists: Vec<Changelist> = panel
        .read(cx)
        .model
        .read(cx)
        .changelists
        .lists
        .iter()
        .filter(|list| current != Some(list.id.as_str()))
        .cloned()
        .collect();
    let exporting: Entity<RepoModel> = panel.read(cx).model.clone();
    let exported: Vec<FileChange> = changes.clone();
    let has_conflicts: bool = changes.iter().any(|change| change.kind == ChangeKind::Conflicted);
    let rolling_back: Entity<CommitPanel> = panel.clone();
    let panel: Entity<CommitPanel> = panel.clone();
    let menu: PopupMenu = menu.when(has_tracked, |menu| {
        menu.item(PopupMenuItem::destructive(tr("Rollback")).on_choose(move |_, window, cx| {
            rolling_back.update(cx, |panel, cx| panel.rollback(changes.clone(), window, cx));
        }))
    });
    if is_simple(cx) { return menu; }
    let menu: PopupMenu = menu.item(
        PopupMenuItem::new(tr("Export as patch"))
            .on_choose(move |_, window, cx| patching::export_changes(&exporting, &exported, name.as_deref(), window, cx))
            .unless(has_conflicts.then_some(tr(HAS_CONFLICTS))),
    );
    menu.submenu(tr("Move to another changelist…"), window, cx, move |menu, _, _| {
        let menu: PopupMenu = lists.iter().fold(menu, |menu, list| {
            let panel: Entity<CommitPanel> = panel.clone();
            let paths: Vec<String> = paths.clone();
            let id: String = list.id.clone();
            menu.item(PopupMenuItem::new(list.name.clone()).on_choose(move |_, _, cx| {
                panel.update(cx, |panel, cx| panel.move_to(&paths, &id, cx));
            }))
        });
        let panel: Entity<CommitPanel> = panel.clone();
        let paths: Vec<String> = paths.clone();
        menu.when(!lists.is_empty(), PopupMenu::separator).item(PopupMenuItem::new(tr("New changelist")).on_choose(
            move |_, window, cx| {
                let paths: Vec<String> = paths.clone();
                panel.update(cx, |panel, cx| panel.new_changelist(paths, window, cx));
            },
        ))
    })
}

/// Button that opens both ways of a patch. Everything is exported when nothing is selected.
fn patch_menu(selected: Vec<FileChange>, model: &Entity<RepoModel>) -> impl IntoElement {
    let model: Entity<RepoModel> = model.clone();
    let menu = menu_button("patch", icon("file-diff", px(15.), rgb(TEXT))).dropdown_menu(move |menu, _, cx| {
        let changes: Vec<FileChange> = match selected.is_empty() {
            true => model.read(cx).status.changes.clone(),
            false => selected.clone(),
        };
        let is_empty: bool = patching::exportable(&model.read(cx).status.changes).next().is_none();
        let (exporting, importing): (Entity<RepoModel>, Entity<RepoModel>) = (model.clone(), model.clone());
        let export = PopupMenuItem::new(tr("Export"))
            .on_choose(move |_, window, cx| patching::export_changes(&exporting, &changes, None, window, cx))
            .unless(is_empty.then_some(tr("There is no change to export")));
        menu.item(export)
            .item(PopupMenuItem::new(tr("Import")).on_choose(move |_, window, cx| patching::pick(&importing, window, cx)))
    });
    explained(tr("Patch…"), menu)
}

fn background_menu(menu: PopupMenu, panel: &Entity<CommitPanel>, cx: &App) -> PopupMenu {
    if is_simple(cx) { return everything_entries(menu, &panel.read(cx).model, cx); }
    let model: Entity<RepoModel> = panel.read(cx).model.clone();
    let panel: Entity<CommitPanel> = panel.clone();
    menu.item(PopupMenuItem::new(tr("New changelist")).on_choose(move |_, window, cx| {
        panel.update(cx, |panel, cx| panel.new_changelist(Vec::new(), window, cx));
    }))
    .item(PopupMenuItem::new(tr("Import patch")).on_choose(move |_, window, cx| patching::pick(&model, window, cx)))
}

fn section_menu(
    menu: PopupMenu,
    panel: &Entity<CommitPanel>,
    list: Option<usize>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let changes: Vec<FileChange> = panel.read(cx).section_changes(list, cx);
    let model: Entity<RepoModel> = panel.read(cx).model.clone();
    let lists: &[Changelist] = &model.read(cx).changelists.lists;
    let Some(changelist) = list.and_then(|list| lists.get(list)).cloned() else {
        let has_new: bool = new_files(&changes).next().is_some();
        let menu: PopupMenu = menu.item(
            PopupMenuItem::destructive(tr("Delete new files"))
                .on_choose(move |_, window, cx| ask_delete_new(&model, window, cx))
                .unless((!has_new).then_some(NO_NEW_FILE)),
        );
        return changes_actions(menu, panel, changes, None, window, cx);
    };
    let is_only: bool = lists.len() == 1;
    let edit = |label: &'static str, edit: Edit| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(label).on_choose(move |_, _, cx| {
            model.update(cx, |model, cx| model.edit_changelists(std::slice::from_ref(&edit), cx));
        })
    };
    let id: String = changelist.id.clone();
    let rename: PopupMenuItem = {
        let model: Entity<RepoModel> = model.clone();
        let list: Changelist = changelist.clone();
        PopupMenuItem::new(tr("Rename")).on_choose(move |_, window, cx| {
            let model: Entity<RepoModel> = model.clone();
            let id: String = list.id.clone();
            let prompt: Prompt = Prompt::new(tr("Rename changelist"), tr("Rename")).input(tr("Name"), list.name.clone());
            prompt::open(prompt, window, cx, move |name, _, cx| {
                let edit: Edit = Edit::Rename { id: id.clone(), name };
                model.update(cx, |model, cx| model.edit_changelists(&[edit], cx));
            });
        })
    };
    let has_changes: bool = !changes.is_empty();
    let is_all_there: bool = changes.len() == model.read(cx).status.changes.len();
    let gathering: Entity<CommitPanel> = panel.clone();
    let gathered: Changelist = changelist.clone();
    let menu: PopupMenu = menu
        .item(rename)
        .when(!changelist.is_active, |menu| {
            menu.item(edit(tr("Set active changelist"), Edit::Activate { id: id.clone() }))
        })
        .item(PopupMenuItem::new(tr("Move files here"))
            .on_choose(move |_, window, cx| {
                gathering.update(cx, |panel, cx| panel.gather(&gathered, window, cx));
            })
            .unless(is_all_there.then_some(tr("Every file is already there"))))
        .when(has_changes, PopupMenu::separator);
    changes_actions(menu, panel, changes, Some(&changelist.id), window, cx)
        .when(!is_only, |menu| menu.separator().item(edit(tr("Delete, move files to active"), Edit::Delete { id })))
}

impl Render for CommitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model: &RepoModel = self.model.read(cx);
        let included: usize = included(model).len();
        let is_busy: bool = model.busy.is_some();
        let operation: Option<Operation> = model.status.operation;
        let is_clean: bool = model.has_status && model.status.changes.is_empty();
        let is_unreadable: bool = !model.has_status && is_git_missing(cx);
        let is_amending: bool = self.amending.is_some();
        let is_amending_pushed: bool = self.amending.as_ref().is_some_and(|amending| amending.is_pushed);
        let has_message: bool = !self.message.read(cx).value().trim().is_empty();
        let has_conflicts: bool = operation::has_conflicts(&model.status);
        let refusal: Option<&'static str> = match () {
            () if is_busy => Some(tr("Wait for the end of what is running")),
            () if has_conflicts => Some(tr(HAS_CONFLICTS)),
            () if included == 0 && !is_amending => Some(tr("Check one file at least")),
            () if !has_message => Some(tr("Write a message first")),
            () => None,
        };
        let committing = |id: &'static str, label: &'static str| {
            let button: TextButton = button(id, label).disabled(refusal.is_some());
            if let Some(reason) = refusal { button.tooltip(reason) } else { button }
        };
        let count: usize = self.rows.len();
        let panel: Entity<Self> = cx.entity();
        // a panel at the bottom is short: the message goes beside the files
        let is_wide: bool = layout(cx).zone_of(Panel::Changes) == Zone::LeftBottom;
        let files: Div = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.render_toolbar(window, cx))
            .children(operation.map(|operation| self.render_operation(operation, cx)))
            .children(self.render_missing(cx))
            .child(
                div()
                    .id("changes")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.))
                    .child(
                        uniform_list("change-rows", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .when(is_clean, |list| {
                        list.child(div().absolute().inset_0().child(empty_state(tr("No local changes"))))
                    })
                    .when(is_unreadable, |list| {
                        let install: TextButton = button("install-git", tr("Install Git")).outline();
                        list.child(
                            div().absolute().inset_0().child(
                                empty_state(tr("Your changes cannot be read without Git"))
                                    .flex_col()
                                    .gap(px(12.))
                                    .child(install.on_click(|_, window, cx| GitDialog::open(window, cx))),
                            ),
                        )
                    })
                    .child(Scrollbar::vertical(&self.scroll))
                    // rows set their own target right after
                    .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        if event.button == MouseButton::Right {
                            this.context = None;
                            cx.notify();
                        }
                    }))
                    .context_menu(move |menu, window, cx| match panel.read(cx).context.clone() {
                        Some(MenuTarget::Files) => files_menu(menu, &panel, window, cx),
                        Some(MenuTarget::Section(list)) => section_menu(menu, &panel, list, window, cx),
                        None => background_menu(menu, &panel, cx),
                    }),
            );
        let Size { width, height } = self.size;
        let height: f32 = height - f32::from(TOOLBAR_HEIGHT);
        let share: f32 = match is_wide {
            true => layout(cx).message_share,
            // buttons and a few lines always fit
            false => layout(cx).message_height_share.max(FORM_MIN_HEIGHT / height.max(1.)).min(1.),
        };
        let form: Div = div()
            .flex()
            .flex_col()
            .flex_none()
            .map(|form| match is_wide {
                true => form.w(relative(share)).h_full().border_l_1(),
                false => form.w_full().h(relative(share)).border_t_1(),
            })
            .border_color(rgb(BORDER))
            .px(px(14.))
            .py(px(10.))
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .font_family(MONO_FONT)
                    .child(Textarea::new(&self.message).h(relative(1.)).text_size(FONT_SIZE)),
            )
            .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                // the field takes these keys for itself, before they are a shortcut
                if !enter.secondary || !Shortcut::Commit.is_on(cx) || Shortcut::Commit.is_changed(cx) { return; }
                cx.stop_propagation();
                logs::action(format_args!("Shortcut to commit"));
                this.commit(false, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !Shortcut::Commit.is_pressed(&event.keystroke, cx) { return; }
                cx.stop_propagation();
                this.commit(false, window, cx);
            }))
            .when(!is_simple(cx), |form| form.child(self.render_options(cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        committing("commit", if is_amending { tr("Amend") } else { tr("Commit") })
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.commit(false, window, cx))),
                    )
                    // a force push is offered once it is amended
                    .when(!is_amending_pushed, |bar| {
                        let label: &str = if is_amending { tr("Amend and push") } else { tr("Commit and push") };
                        bar.child(
                            committing("commit-push", label)
                                .outline()
                                .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                        )
                    })
                    .child(div().flex_1())
                    .when(included > 0, |bar| {
                        bar.child(div().text_color(rgb(TEXT_FAINT)).child(count_label(included)))
                    }),
            );
        let begin = |this: &mut Self, resize: Resize| this.resize = Some(resize);
        let resizer: Div = if is_wide {
            let divider: Stateful<Div> = layout::divider(Divider::Message, share, width, cx, begin);
            div().absolute().top_0().bottom_0().left(px(width * (1. - share) - GAP / 2.)).child(divider)
        } else {
            let divider: Stateful<Div> = layout::divider(Divider::MessageBelow, share, height, cx, begin);
            div().absolute().left_0().right_0().top(px(height * (1. - share) - GAP / 2.)).child(divider)
        };
        let body: Stateful<Div> = div()
            .id("commit-panel")
            .flex()
            .flex_col()
            .size_full()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedDivider>, _, cx| {
                if let Some(resize) = this.resize {
                    resize.follow(event, cx);
                }
            }));
        body.child(panel_header(tr("Changes"))).child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .when(!is_wide, |body| body.flex_col())
                .child(files)
                .child(form)
                .child(resizer),
        )
    }
}
