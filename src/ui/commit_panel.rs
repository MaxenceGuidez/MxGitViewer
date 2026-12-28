use super::details_panel::{count_label, secondary_label};
use super::inclusion::Inclusion;
use super::file_picker::{Entry, FilePicker, Files};
use super::layout::{self, Divider, DraggedDivider, GAP, Resize, SharedLayout, layout, update_layout};
use super::model::{Document, ModelEvent, RepoModel};
use super::prompt::{self, Prompt};
use super::theme::*;
use super::tree::{Node, TreeRow, flat_rows, tree_rows};
use super::widgets::{
    button, checkbox, chevron, dragged_label, empty_state, file_icon, file_label, icon, icon_button, panel_header, path_menus,
    separator, toggle_button, toolbar,
};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, relative, rgb, uniform_list,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::Disableable as _;
use mx_git_viewer::changelists::{self, Changelist, Edit, ListedChange, Source};
use mx_git_viewer::git::command::{self, CommitRequest, Side};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::status::{ChangeKind, FileChange, Operation};
use mx_git_viewer::settings::{Panel, Zone};
use rustc_hash::FxHashSet;
use std::cmp::Ordering;
use std::ops::Range;
use std::path::Path;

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

pub struct CommitPanel {
    model: Entity<RepoModel>,
    message: Entity<TextareaState>,
    rows: Vec<Row>,
    collapsed: FxHashSet<String>,
    selected: FxHashSet<String>,
    anchor: Option<usize>,
    context: Option<MenuTarget>,
    /// Grouping the rows were made with.
    was_flat: bool,
    is_amend: bool,
    draft: String,
    /// Width of the panel, given by the one that places it.
    pub width: f32,
    resize: Option<Resize>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl CommitPanel {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message: Entity<TextareaState> = cx.new(|cx| TextareaState::new(window, cx).placeholder("Commit Message"));
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::StatusChanged) {
                    this.rebuild(cx);
                }
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.observe_global::<SharedLayout>(|this, cx| {
                if this.was_flat != layout(cx).is_changes_flat {
                    this.rebuild(cx);
                }
            }),
            cx.subscribe(&message, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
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
            was_flat: false,
            is_amend: false,
            draft: String::new(),
            width: 0.,
            resize: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.was_flat = layout(cx).is_changes_flat;
        let model: &RepoModel = self.model.read(cx);
        let changes: &[FileChange] = &model.status.changes;
        self.selected.retain(|path| model.change_of(path).is_some());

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
            let is_open: bool = !self.collapsed.contains(&key);
            let tree: Vec<TreeRow> = match (is_open, self.was_flat) {
                (false, _) => Vec::new(),
                (true, true) => flat_rows(&files),
                (true, false) => tree_rows(changes, &files, &|path| !self.collapsed.contains(path)),
            };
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

    fn commit(&mut self, then_push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message: String = self.message.read(cx).value().trim().to_owned();
        let model: &RepoModel = self.model.read(cx);
        let changes: Vec<(FileChange, Inclusion)> = included(model)
            .into_iter()
            .map(|change| (change.clone(), model.inclusion(&change.path).clone()))
            .collect();
        if message.is_empty() || (changes.is_empty() && !self.is_amend) || has_conflicts(model) { return; }
        let is_amend: bool = self.is_amend;
        let is_merging: bool = model.status.operation.is_some();
        let count: usize = changes.len();
        let committed: Vec<(FileChange, Inclusion)> = changes.clone();
        let job = move |workdir: &Path| -> Result<()> {
            let mut request: CommitRequest<'_> = CommitRequest {
                message: &message,
                amend: is_amend,
                paths: Vec::new(),
                untracked: Vec::new(),
                partial: Vec::new(),
                merging: is_merging,
            };
            for (change, inclusion) in changes {
                if let Inclusion::Rows(selection) = inclusion {
                    request.partial.push((change, selection));
                    continue;
                }
                if change.kind == ChangeKind::Untracked {
                    request.untracked.push(change.path.clone());
                }
                request.paths.extend(change.all_paths().cloned());
            }
            command::commit(workdir, &request)
        };
        let success: String = format!("Committed {}", count_label(count));
        let task = self.model.update(cx, |model, cx| model.execute("Committing…", Some(success.into()), job, cx));
        cx.spawn_in(window, async move |this, cx| {
            if !task.await { return; }
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_amend = false;
                this.model.update(cx, |model, cx| model.forget_committed(&committed, cx));
                this.draft.clear();
                this.message.update(cx, |message, cx| message.set_value("", window, cx));
                if then_push {
                    this.model.update(cx, |model, cx| model.push(cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_amend = !self.is_amend;
        cx.notify();
        if !self.is_amend {
            let draft: String = std::mem::take(&mut self.draft);
            self.message.update(cx, |message, cx| message.set_value(draft, window, cx));
            return;
        }
        self.draft = self.message.read(cx).value().to_string();
        let workdir: std::path::PathBuf = self.model.read(cx).workdir.clone();
        let read = cx.background_executor().spawn(async move { command::read(&workdir, &["log", "-1", "--format=%B"]) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(last) = read.await else { return };
            let last: String = String::from_utf8_lossy(&last).trim().to_owned();
            let _ = this.update_in(cx, |this, window, cx| {
                if this.is_amend {
                    this.message.update(cx, |message, cx| message.set_value(last, window, cx));
                }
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
        self.model.update(cx, |model, cx| model.execute("Adding…", None, job, cx))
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
        if modifiers.shift {
            let anchor: usize = self.anchor.unwrap_or(index).min(self.rows.len() - 1);
            let paths: Vec<String> = self.rows[anchor.min(index)..=anchor.max(index)]
                .iter()
                .filter_map(|row| match row {
                    Row::Tree { row: TreeRow { node: Node::File { index }, .. } } => model.status.changes.get(*index),
                    _ => None,
                })
                .map(|change| change.path.clone())
                .collect();
            self.selected = FxHashSet::from_iter(paths);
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

    fn show_diff(&self, change: FileChange, cx: &mut Context<Self>) {
        self.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(Document::Diff { source: DiffSource::Worktree, change })));
    }

    /// Asks which files to roll back among all of them, starting with some selected.
    fn rollback(&mut self, selected: Vec<FileChange>, window: &mut Window, cx: &mut Context<Self>) {
        let model: Entity<RepoModel> = self.model.clone();
        let entries: Vec<Entry> =
            model.read(cx).status.changes.iter().filter(|change| change.kind != ChangeKind::Untracked).map(Entry::from).collect();
        if entries.is_empty() { return; }
        FilePicker::new(Files::Listed(entries), "Rollback")
            .message("Local modifications of the selected files are permanently lost. New files are kept as unversioned.")
            .selected(selected.into_iter().map(|change| change.path).collect())
            .danger()
            .open("Rollback Changes", window, cx, move |selection, _, cx| {
                model.update(cx, |model, cx| {
                    let changes: Vec<FileChange> =
                        selection.files.iter().filter_map(|path| model.change_of(path)).cloned().collect();
                    model.execute("Rolling back…", None, move |workdir| roll_back(workdir, &changes), cx).detach();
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
        FilePicker::new(Files::Listed(entries), "Move").open(
            format!("Move Files to {}", list.name),
            window,
            cx,
            move |selection, _, cx| panel.update(cx, |panel, cx| panel.move_to(&selection.files, &id, cx)),
        );
    }

    fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model: Entity<RepoModel> = self.model.clone();
        let prompt: Prompt = Prompt::new("Stash all changes", "Stash")
            .message("Every change, unversioned files included, moves to a stash. Find it in the branches panel.")
            .input("Message (optional)", "")
            .allow_empty();
        prompt::open(prompt, window, cx, move |message, _, cx| {
            let mut args: Vec<&str> = vec!["stash", "push", "--include-untracked"];
            if !message.is_empty() {
                args.extend(["-m", &message]);
            }
            model.update(cx, |model, cx| model.git("Stashing…", &args, cx));
        });
    }

    fn new_changelist(&mut self, moved: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let panel: Entity<Self> = cx.entity();
        prompt::open(Prompt::new("New changelist", "Create").input("Name", ""), window, cx, move |name, _, cx| {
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
        let name: String = changelist.map_or_else(|| "Unversioned Files".to_owned(), |list| list.name.clone());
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
            .child(if count > 0 { chevron(is_open).into_any_element() } else { div().w(px(14.)).into_any_element() })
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
                this.context = Some(MenuTarget::Section(list));
                this.selected.clear();
                if !this.collapsed.remove(&key) {
                    this.collapsed.insert(key.clone());
                }
                this.rebuild(cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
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

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
        let base: Stateful<Div> = div()
            .id(index)
            .flex()
            .items_center()
            .h(TREE_ROW_HEIGHT)
            .w_full()
            .pl(px(22. + 16. * row.depth as f32))
            .pr(px(8.))
            .gap(px(6.))
            .rounded(px(5.));
        match row.node {
            Node::Directory { path, label, count } => {
                let is_open: bool = !self.collapsed.contains(&path);
                let inside: Vec<&FileChange> = self.rows[..index]
                    .iter()
                    .rev()
                    .find_map(|row| match row {
                        Row::Section { files, .. } => Some(files),
                        Row::Tree { .. } => None,
                    })
                    .into_iter()
                    .flatten()
                    .filter_map(|&file| model.status.changes.get(file))
                    .filter(|change| change.path.starts_with(&path))
                    .collect();
                let (is_any, is_all): (bool, bool) = included_among(model, &inside);
                let paths: Vec<String> = inside.iter().map(|change| change.path.clone()).collect();
                base.hover(|style| style.bg(rgb(HOVER)))
                    .child(chevron(is_open))
                    .child(checkbox(("directory", index), is_any, !is_all).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.include(paths.clone(), !is_all, cx);
                        },
                    )))
                    .child(icon("folder", px(14.), rgb(0xb4b8bf)))
                    .child(div().truncate().child(label))
                    .child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(count_label(count)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&path) {
                            this.collapsed.insert(path.clone());
                        }
                        this.rebuild(cx);
                    }))
                    .into_any_element()
            }
            Node::File { index: file } => {
                let Some(change) = model.status.changes.get(file) else { return base.into_any_element() };
                let inclusion: &Inclusion = model.inclusion(&change.path);
                let (is_any, is_all): (bool, bool) = (*inclusion != Inclusion::None, *inclusion == Inclusion::All);
                let is_selected: bool = self.selected.contains(&change.path);
                let path: String = change.path.clone();
                let context_path: String = change.path.clone();
                let dragged: Vec<String> =
                    if is_selected { self.selected.iter().cloned().collect() } else { vec![change.path.clone()] };
                base.when(is_selected, |row| row.bg(rgb(SELECTION)))
                    .when(!is_selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                    .child(div().flex_none().w(px(14.)))
                    .child(checkbox(("file", index), is_any, !is_all).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let paths: Vec<String> = if this.selected.contains(&path) {
                            this.selected.iter().cloned().collect()
                        } else {
                            vec![path.clone()]
                        };
                        this.include(paths, !is_all, cx);
                    })))
                    .child(file_icon(change.file_name()))
                    .child(file_label(change))
                    .child(secondary_label(change, self.was_flat))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.context = Some(MenuTarget::Files);
                        this.click_file(index, file, event, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        this.context = Some(MenuTarget::Files);
                        if !this.selected.contains(&context_path) {
                            this.selected = FxHashSet::from_iter([context_path.clone()]);
                        }
                        cx.notify();
                    }))
                    .on_drag(DraggedFiles(dragged), |files, _, _, cx| {
                        let label: String = count_label(files.0.len());
                        cx.new(|_| dragged_label(label))
                    })
                    .into_any_element()
            }
        }
    }

    fn render_operation(&self, operation: Operation, cx: &mut Context<Self>) -> impl IntoElement {
        let command: &'static str = operation.command();
        let has_conflicts: bool = has_conflicts(self.model.read(cx));
        let text: String = if has_conflicts {
            format!("Conflicts in the {command}")
        } else {
            format!("A {command} is in progress")
        };
        let action = |id: &'static str, label: &'static str, flag: &'static str, cx: &mut Context<Self>| {
            let is_disabled: bool = has_conflicts && flag == "--continue";
            button(id, label).outline().disabled(is_disabled).on_click(cx.listener(move |this, _, _, cx| {
                this.model.update(cx, |model, cx| model.git("Working…", &[command, flag], cx));
            }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .bg(rgb(0x3d3223))
            .child(icon("triangle-alert", px(15.), rgb(YELLOW)))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(action("continue", "Continue", "--continue", cx))
            .child(action("abort", "Abort", "--abort", cx))
    }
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

fn has_conflicts(model: &RepoModel) -> bool {
    model.status.changes.iter().any(|change| change.kind == ChangeKind::Conflicted)
}

fn untracked<'a>(changes: impl Iterator<Item = &'a FileChange>) -> Vec<String> {
    changes.filter(|change| change.kind == ChangeKind::Untracked).map(|change| change.path.clone()).collect()
}

fn section_key(list: Option<&Changelist>) -> String {
    list.map_or_else(|| "//unversioned".to_owned(), |list| format!("//{}", list.id))
}

fn roll_back(workdir: &Path, changes: &[FileChange]) -> Result<()> {
    let paths = |kinds: &[ChangeKind]| -> Vec<String> {
        changes.iter().filter(|change| kinds.contains(&change.kind)).map(|change| change.path.clone()).collect()
    };
    let renamed: Vec<String> = paths(&[ChangeKind::Renamed]);
    let mut restored: Vec<String> = paths(&[ChangeKind::Modified, ChangeKind::Deleted, ChangeKind::Conflicted]);
    restored.extend(changes.iter().filter_map(|change| change.old_path.clone()));
    command::run_on_paths(workdir, &["rm", "--cached", "--quiet", "--force"], &paths(&[ChangeKind::Added]))?;
    command::run_on_paths(workdir, &["rm", "--quiet", "--force"], &renamed)?;
    command::run_on_paths(workdir, &["restore", "--source=HEAD", "--staged", "--worktree"], &restored)
}

fn add_to_ignore(workdir: &Path, paths: &[String]) -> Result<()> {
    let file: std::path::PathBuf = workdir.join(".gitignore");
    let mut content: String = std::fs::read_to_string(&file).unwrap_or_default();
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    for path in paths {
        content.push_str(&format!("/{path}\n"));
    }
    Ok(std::fs::write(file, content)?)
}

fn files_menu(
    menu: PopupMenu,
    panel: &Entity<CommitPanel>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let changes: Vec<FileChange> = panel.read(cx).selected_changes(cx);
    let Some(first) = changes.first().cloned() else { return menu.label("Select a file") };
    let model: Entity<RepoModel> = panel.read(cx).model.clone();
    let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    let untracked: Vec<String> = untracked(changes.iter());
    let workdir: std::path::PathBuf = model.read(cx).workdir.clone();

    let show: PopupMenuItem = {
        let panel: Entity<CommitPanel> = panel.clone();
        PopupMenuItem::new("Show Diff").on_click(move |_, _, cx| {
            let change: FileChange = first.clone();
            panel.update(cx, |panel, cx| panel.show_diff(change, cx));
        })
    };
    let mut menu: PopupMenu = menu.item(show);
    let conflicts: Vec<String> = changes
        .iter()
        .filter(|change| change.kind == ChangeKind::Conflicted)
        .map(|change| change.path.clone())
        .collect();
    if !conflicts.is_empty() {
        // a rebase replays your commits onto the other branch, which swaps the sides
        let (yours, theirs): (Side, Side) = match model.read(cx).status.operation {
            Some(Operation::Rebase) => (Side::Theirs, Side::Ours),
            _ => (Side::Ours, Side::Theirs),
        };
        let resolve = |label: &'static str, side: Option<Side>| {
            let model: Entity<RepoModel> = model.clone();
            let conflicts: Vec<String> = conflicts.clone();
            PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let paths: Vec<String> = conflicts.clone();
                let job = move |workdir: &Path| match side {
                    Some(side) => command::accept_side(workdir, side, &paths),
                    None => command::run_on_paths(workdir, &["add", "--all"], &paths),
                };
                model.update(cx, |model, cx| model.execute("Resolving…", None, job, cx).detach());
            })
        };
        menu = menu
            .separator()
            .item(resolve("Accept Yours", Some(yours)))
            .item(resolve("Accept Theirs", Some(theirs)))
            .item(resolve("Mark as Resolved", None))
            .separator();
    }
    menu = changes_actions(menu, panel, changes, None, window, cx);
    if !untracked.is_empty() {
        menu = menu.item(PopupMenuItem::new("Add to .gitignore").on_click(move |_, _, cx| {
            let paths: Vec<String> = untracked.clone();
            model.update(cx, |model, cx| {
                model.execute("Ignoring…", None, move |workdir| add_to_ignore(workdir, &paths), cx).detach();
            });
        }));
    }
    path_menus(menu.separator(), workdir, paths, window, cx)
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
    let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
    let untracked: Vec<String> = untracked(changes.iter());
    let has_tracked: bool = untracked.len() < changes.len();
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
    let rolling_back: Entity<CommitPanel> = panel.clone();
    let panel: Entity<CommitPanel> = panel.clone();
    menu.when(has_tracked, |menu| {
        menu.item(PopupMenuItem::new("Rollback…").on_click(move |_, window, cx| {
            rolling_back.update(cx, |panel, cx| panel.rollback(changes.clone(), window, cx));
        }))
    })
    .submenu("Move to Another Changelist", window, cx, move |menu, _, _| {
        let menu: PopupMenu = lists.iter().fold(menu, |menu, list| {
            let panel: Entity<CommitPanel> = panel.clone();
            let paths: Vec<String> = paths.clone();
            let id: String = list.id.clone();
            menu.item(PopupMenuItem::new(list.name.clone()).on_click(move |_, _, cx| {
                panel.update(cx, |panel, cx| panel.move_to(&paths, &id, cx));
            }))
        });
        let panel: Entity<CommitPanel> = panel.clone();
        let paths: Vec<String> = paths.clone();
        menu.when(!lists.is_empty(), PopupMenu::separator).item(PopupMenuItem::new("New Changelist…").on_click(
            move |_, window, cx| {
                let paths: Vec<String> = paths.clone();
                panel.update(cx, |panel, cx| panel.new_changelist(paths, window, cx));
            },
        ))
    })
}

fn background_menu(menu: PopupMenu, panel: &Entity<CommitPanel>) -> PopupMenu {
    let panel: Entity<CommitPanel> = panel.clone();
    menu.item(PopupMenuItem::new("New Changelist…").on_click(move |_, window, cx| {
        panel.update(cx, |panel, cx| panel.new_changelist(Vec::new(), window, cx));
    }))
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
        return changes_actions(menu, panel, changes, None, window, cx);
    };
    let is_only: bool = lists.len() == 1;
    let edit = |label: &'static str, edit: Edit| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
            model.update(cx, |model, cx| model.edit_changelists(std::slice::from_ref(&edit), cx));
        })
    };
    let id: String = changelist.id.clone();
    let rename: PopupMenuItem = {
        let model: Entity<RepoModel> = model.clone();
        let list: Changelist = changelist.clone();
        PopupMenuItem::new("Rename…").on_click(move |_, window, cx| {
            let model: Entity<RepoModel> = model.clone();
            let id: String = list.id.clone();
            let prompt: Prompt = Prompt::new("Rename changelist", "Rename").input("Name", list.name.clone());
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
            menu.item(edit("Set Active Changelist", Edit::Activate { id: id.clone() }))
        })
        .item(PopupMenuItem::new("Move Files Here…").disabled(is_all_there).on_click(move |_, window, cx| {
            gathering.update(cx, |panel, cx| panel.gather(&gathered, window, cx));
        }))
        .when(has_changes, PopupMenu::separator);
    changes_actions(menu, panel, changes, Some(&changelist.id), window, cx)
        .when(!is_only, |menu| menu.separator().item(edit("Delete, Move Files to Active", Edit::Delete { id })))
}

impl Render for CommitPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model: &RepoModel = self.model.read(cx);
        let included: usize = included(model).len();
        let is_busy: bool = model.busy.is_some();
        let operation: Option<Operation> = model.status.operation;
        let has_tracked: bool = model.status.changes.iter().any(|change| change.kind != ChangeKind::Untracked);
        let is_clean: bool = model.has_status && model.status.changes.is_empty();
        let has_message: bool = !self.message.read(cx).value().trim().is_empty();
        let has_conflicts: bool = has_conflicts(model);
        let can_commit: bool = !has_conflicts && has_message && (included > 0 || self.is_amend) && !is_busy;
        let source: Source = model.changelists.source;
        let pending: usize = model.changelists.pending;
        let link_color: u32 = match source {
            Source::Linked => GREEN,
            _ if pending > 0 => YELLOW,
            _ => TEXT_FAINT,
        };
        let ide: Option<String> = model.changelists.live.as_ref().map(|live| live.ide.clone());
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
            .child(
                toolbar()
                    .child(icon_button("refresh-changes", "refresh-cw", "Refresh", true).on_click(cx.listener(
                        |this, _, _, cx| this.model.update(cx, |model, cx| model.refresh(cx)),
                    )))
                    .child(
                        icon_button("rollback", "undo-2", "Rollback…", has_tracked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.rollback(this.selected_changes(cx), window, cx);
                            })),
                    )
                    .child(
                        icon_button("stash", "archive", "Stash all changes…", !is_clean)
                            .on_click(cx.listener(|this, _, window, cx| this.stash(window, cx))),
                    )
                    .child(
                        icon_button("new-changelist", "list-plus", "New changelist…", true)
                            .on_click(cx.listener(|this, _, window, cx| this.new_changelist(Vec::new(), window, cx))),
                    )
                    .child(separator())
                    .child(
                        toggle_button("group-changes", "folder-tree", "Group by directory", !self.was_flat).on_click(
                            |_, _, cx| update_layout(cx, |layout| layout.is_changes_flat = !layout.is_changes_flat),
                        ),
                    )
                    .when(!self.was_flat, |bar| {
                        bar.child(
                            icon_button("expand-changes", "chevrons-up-down", "Expand all", true)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_directories(true, cx))),
                        )
                        .child(
                            icon_button("collapse-changes", "chevrons-down-up", "Collapse all", true)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_directories(false, cx))),
                        )
                    }),
            )
            .children(operation.map(|operation| self.render_operation(operation, cx)))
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
                        list.child(div().absolute().inset_0().child(empty_state("No local changes")))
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
                        None => background_menu(menu, &panel),
                    }),
            )
            .when(source != Source::Own, |view| {
                let text: String = match (source, pending) {
                    (Source::Linked, _) => {
                        format!("Changelists and picked lines are live with {}", ide.unwrap_or_default())
                    }
                    (Source::IdeOpen, 0) => "Changelists follow your open JetBrains IDE".into(),
                    (Source::IdeOpen, _) => {
                        "Changelist edits will reach your JetBrains IDE once it closes this project".into()
                    }
                    _ => "Changelists are shared with your JetBrains IDE".into(),
                };
                view.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .px(px(14.))
                        .py(px(6.))
                        .text_size(SMALL_FONT_SIZE)
                        .text_color(rgb(TEXT_FAINT))
                        .child(icon("link", px(12.), rgb(link_color)))
                        .child(div().flex_1().min_w_0().child(text)),
                )
            });
        let share: f32 = layout(cx).message_share;
        let form: Div = div()
            .flex()
            .flex_col()
            .flex_none()
            .map(|form| match is_wide {
                true => form.w(relative(share)).h_full().border_l_1(),
                false => form.w_full().h(relative(0.36)).min_h(px(180.)).border_t_1(),
            })
            .border_color(rgb(BORDER))
            .px(px(14.))
            .py(px(10.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("amend")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(checkbox("amend-box", self.is_amend, false))
                            .child("Amend")
                            .tooltip(|window, cx| {
                                Tooltip::new("Replace the last commit instead of adding a new one").build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_amend(window, cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .font_family(MONO_FONT)
                    .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" && event.keystroke.modifiers.secondary(cx) {
                            cx.stop_propagation();
                            this.commit(false, window, cx);
                        }
                    }))
                    .child(Textarea::new(&self.message).h(relative(1.)).text_size(FONT_SIZE)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        button("commit", if self.is_amend { "Amend Commit" } else { "Commit" })
                            .primary()
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(false, window, cx))),
                    )
                    .child(
                        button("commit-push", "Commit and Push")
                            .outline()
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                    )
                    .child(div().flex_1())
                    .when(included > 0, |bar| {
                        bar.child(div().text_color(rgb(TEXT_FAINT)).child(count_label(included)))
                    }),
            );
        let width: f32 = self.width;
        let resizer: Option<Div> = is_wide.then(|| {
            let begin = |this: &mut Self, resize: Resize| this.resize = Some(resize);
            let divider: Stateful<Div> = layout::divider(Divider::Message, share, width, cx, begin);
            div().absolute().top_0().bottom_0().left(px(width * (1. - share) - GAP / 2.)).child(divider)
        });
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
        body.child(panel_header("Changes")).child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .when(!is_wide, |body| body.flex_col())
                .child(files)
                .child(form)
                .children(resizer),
        )
    }
}
