use super::details_panel::{count_label, secondary_label};
use super::model::{ModelEvent, RepoModel};
use super::prompt::{self, Prompt};
use super::theme::*;
use super::tree::{Node, TreeRow, flatten};
use super::widgets::{chevron, empty_state, file_icon, file_label, icon, icon_button, open_in_explorer, separator, toolbar};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, relative, rgb, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Disableable as _, Sizable as _};
use mx_git_viewer::changelists::{self, Changelist, Edit, ListedChange, Source};
use mx_git_viewer::git::command::{self, CommitRequest, Side};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::status::{ChangeKind, FileChange, Operation};
use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Debug)]
enum Row {
    /// A changelist, or the unversioned files when `list` is `None`.
    Section { list: Option<usize>, files: Vec<usize> },
    Tree { list: Option<usize>, row: TreeRow },
}

#[derive(Clone, Debug, PartialEq)]
enum MenuTarget {
    Section(Option<usize>),
    Files,
}

#[derive(Clone)]
struct DraggedFiles(Vec<String>);

impl Render for DraggedFiles {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_size(FONT_SIZE)
            .text_color(rgb(TEXT))
            .child(count_label(self.0.len()))
    }
}

pub struct CommitPanel {
    model: Entity<RepoModel>,
    message: Entity<TextareaState>,
    rows: Vec<Row>,
    collapsed: FxHashSet<String>,
    /// Checkbox changes made by the user, over the defaults.
    overrides: FxHashMap<String, bool>,
    selected: FxHashSet<String>,
    anchor: Option<usize>,
    context: Option<MenuTarget>,
    is_flat: bool,
    is_amend: bool,
    draft: String,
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
            overrides: FxHashMap::default(),
            selected: FxHashSet::default(),
            anchor: None,
            context: None,
            is_flat: false,
            is_amend: false,
            draft: String::new(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let changes: &[FileChange] = &model.status.changes;
        self.overrides.retain(|path, _| changes.iter().any(|change| change.path == *path));
        self.selected.retain(|path| changes.iter().any(|change| change.path == *path));

        let mut files: Vec<Vec<usize>> = vec![Vec::new(); model.changelists.lists.len()];
        let mut unversioned: Vec<usize> = Vec::new();
        for (index, change) in changes.iter().enumerate() {
            match change.kind {
                ChangeKind::Untracked => unversioned.push(index),
                _ => files[model.changelists.list_of(change)].push(index),
            }
        }
        let mut rows: Vec<Row> = Vec::new();
        let mut push = |list: Option<usize>, key: String, files: Vec<usize>| {
            let is_open: bool = !self.collapsed.contains(&key);
            let tree: Vec<TreeRow> =
                if is_open { flatten(changes, &files, &self.collapsed, self.is_flat) } else { Vec::new() };
            rows.push(Row::Section { list, files });
            rows.extend(tree.into_iter().map(|row| Row::Tree { list, row }));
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

    fn is_included(&self, change: &FileChange, list: Option<usize>, model: &RepoModel) -> bool {
        self.overrides.get(&change.path).copied().unwrap_or_else(|| {
            list.and_then(|list| model.changelists.lists.get(list)).is_some_and(|list| list.is_active)
        })
    }

    fn included<'a>(&self, model: &'a RepoModel) -> Vec<&'a FileChange> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Section { list, files } => Some((*list, files)),
                Row::Tree { .. } => None,
            })
            .flat_map(|(list, files)| files.iter().map(move |&file| (list, file)))
            .filter_map(|(list, file)| Some((list, model.status.changes.get(file)?)))
            .filter(|(list, change)| self.is_included(change, *list, model))
            .map(|(_, change)| change)
            .collect()
    }

    fn set_included(&mut self, paths: Vec<String>, is_included: bool, cx: &mut Context<Self>) {
        self.overrides.extend(paths.into_iter().map(|path| (path, is_included)));
        cx.notify();
    }

    fn selected_changes(&self, cx: &App) -> Vec<FileChange> {
        let changes: &[FileChange] = &self.model.read(cx).status.changes;
        changes.iter().filter(|change| self.selected.contains(&change.path)).cloned().collect()
    }

    fn commit(&mut self, then_push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message: String = self.message.read(cx).value().trim().to_owned();
        let model: &RepoModel = self.model.read(cx);
        let changes: Vec<FileChange> = self.included(model).into_iter().cloned().collect();
        if message.is_empty() || (changes.is_empty() && !self.is_amend) || has_conflicts(model) { return; }
        let is_amend: bool = self.is_amend;
        let is_merging: bool = model.status.operation.is_some();
        let count: usize = changes.len();
        let job = move |workdir: &Path| -> Result<()> {
            let untracked: Vec<String> = changes
                .iter()
                .filter(|change| change.kind == ChangeKind::Untracked)
                .map(|change| change.path.clone())
                .collect();
            let paths: Vec<String> = changes.iter().flat_map(FileChange::all_paths).cloned().collect();
            command::commit(
                workdir,
                &CommitRequest { message: &message, amend: is_amend, paths, untracked, merging: is_merging },
            )
        };
        let success: String = format!("Committed {}", count_label(count));
        let task = self.model.update(cx, |model, cx| model.execute("Committing…", Some(success.into()), job, cx));
        cx.spawn_in(window, async move |this, cx| {
            if !task.await { return; }
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_amend = false;
                this.overrides.clear();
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

    fn move_to(&mut self, paths: &[String], list: &str, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            let edits: Vec<Edit> = model
                .status
                .changes
                .iter()
                .filter(|change| change.kind != ChangeKind::Untracked && paths.contains(&change.path))
                .map(|change| Edit::Move { change: ListedChange::from(change), list: list.to_owned() })
                .collect();
            if !edits.is_empty() {
                model.edit_changelists(&edits, cx);
            }
        });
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
                    Row::Tree { row: TreeRow { node: Node::File { index }, .. }, .. } => model.status.changes.get(*index),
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
        self.model.update(cx, |_, cx| cx.emit(ModelEvent::OpenDiff { source: DiffSource::Worktree, change }));
    }

    fn rollback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes: Vec<FileChange> =
            self.selected_changes(cx).into_iter().filter(|change| change.kind != ChangeKind::Untracked).collect();
        if changes.is_empty() { return; }
        let model: Entity<RepoModel> = self.model.clone();
        let names: Vec<&str> = changes.iter().take(6).map(|change| change.path.as_str()).collect();
        let more: String =
            if changes.len() > names.len() { format!("\nand {} more", changes.len() - names.len()) } else { String::new() };
        let prompt: Prompt = Prompt::new(format!("Roll back {}?", count_label(changes.len())), "Rollback")
            .message(format!("Local modifications are permanently lost. New files are kept as unversioned.\n\n{}{more}", names.join("\n")))
            .danger();
        prompt::open(prompt, window, cx, move |_, _, cx| {
            let changes: Vec<FileChange> = changes.clone();
            model.update(cx, |model, cx| {
                model.execute("Rolling back…", None, move |workdir| roll_back(workdir, &changes), cx).detach();
            });
        });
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
        let is_active: bool = changelist.is_some_and(|list| list.is_active);
        let is_open: bool = !self.collapsed.contains(&key);
        let changes: Vec<&FileChange> = files.iter().filter_map(|&file| model.status.changes.get(file)).collect();
        let included: usize = changes.iter().filter(|change| self.is_included(change, list, model)).count();
        let paths: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
        let is_all: bool = included == paths.len();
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
                row.child(checkbox(("section", index), included > 0, !is_all).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_included(paths.clone(), !is_all, cx);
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
            .when_some(target, |row, target| {
                row.drag_over::<DraggedFiles>(|style, _, _, _| style.bg(rgb(SELECTION)))
                    .on_drop(cx.listener(move |this, files: &DraggedFiles, _, cx| this.move_to(&files.0, &target, cx)))
            })
            .into_any_element()
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|index| Some((index, self.rows.get(index)?.clone())))
            .map(|(index, row)| match row {
                Row::Section { list, files } => self.render_section(index, list, &files, cx),
                Row::Tree { list, row } => self.render_tree_row(index, list, row, cx),
            })
            .collect()
    }

    fn render_tree_row(&self, index: usize, list: Option<usize>, row: TreeRow, cx: &mut Context<Self>) -> AnyElement {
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
                let included: usize = inside.iter().filter(|change| self.is_included(change, list, model)).count();
                let is_all: bool = included == inside.len();
                let paths: Vec<String> = inside.iter().map(|change| change.path.clone()).collect();
                base.hover(|style| style.bg(rgb(HOVER)))
                    .child(chevron(is_open))
                    .child(checkbox(("directory", index), included > 0, !is_all).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_included(paths.clone(), !is_all, cx);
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
                let is_included: bool = self.is_included(change, list, model);
                let is_selected: bool = self.selected.contains(&change.path);
                let path: String = change.path.clone();
                let context_path: String = change.path.clone();
                let dragged: Vec<String> =
                    if is_selected { self.selected.iter().cloned().collect() } else { vec![change.path.clone()] };
                base.when(is_selected, |row| row.bg(rgb(SELECTION)))
                    .when(!is_selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                    .child(div().flex_none().w(px(14.)))
                    .child(checkbox(("file", index), is_included, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let paths: Vec<String> = if this.selected.contains(&path) {
                            this.selected.iter().cloned().collect()
                        } else {
                            vec![path.clone()]
                        };
                        this.set_included(paths, !is_included, cx);
                    })))
                    .child(file_icon(change))
                    .child(file_label(change))
                    .child(secondary_label(change, self.is_flat))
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
                        let files: DraggedFiles = files.clone();
                        cx.new(|_| files)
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
        let button = |id: &'static str, label: &'static str, flag: &'static str, cx: &mut Context<Self>| {
            let is_disabled: bool = has_conflicts && flag == "--continue";
            Button::new(id).small().outline().label(label).disabled(is_disabled).on_click(cx.listener(move |this, _, _, cx| {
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
            .child(button("continue", "Continue", "--continue", cx))
            .child(button("abort", "Abort", "--abort", cx))
    }
}

fn has_conflicts(model: &RepoModel) -> bool {
    model.status.changes.iter().any(|change| change.kind == ChangeKind::Conflicted)
}

fn section_key(list: Option<&Changelist>) -> String {
    list.map_or_else(|| "//unversioned".to_owned(), |list| format!("//{}", list.id))
}

fn checkbox(id: impl Into<gpui::ElementId>, is_checked: bool, is_partial: bool) -> Stateful<Div> {
    let glyph: &str = if is_partial { "minus" } else { "check" };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(15.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if is_checked { ACCENT } else { 0x5a5d63 }))
        .bg(rgb(if is_checked { ACCENT } else { RAISED }))
        .when(is_checked, |field| field.child(icon(glyph, px(11.), rgb(0xffffff))))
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
    let has_tracked: bool = changes.iter().any(|change| change.kind != ChangeKind::Untracked);
    let untracked: Vec<String> = changes
        .iter()
        .filter(|change| change.kind == ChangeKind::Untracked)
        .map(|change| change.path.clone())
        .collect();
    let file: std::path::PathBuf = model.read(cx).workdir.join(&first.path);
    let copied: String = paths.join("\n");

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
    if has_tracked {
        let rollback: Entity<CommitPanel> = panel.clone();
        let lists: Vec<Changelist> = model.read(cx).changelists.lists.clone();
        let panel: Entity<CommitPanel> = panel.clone();
        menu = menu
            .item(PopupMenuItem::new("Rollback…").on_click(move |_, window, cx| {
                rollback.update(cx, |panel, cx| panel.rollback(window, cx));
            }))
            .separator()
            .submenu("Move to Another Changelist", window, cx, move |menu, _, _| {
                let mut menu: PopupMenu = menu;
                for list in &lists {
                    let panel: Entity<CommitPanel> = panel.clone();
                    let paths: Vec<String> = paths.clone();
                    let id: String = list.id.clone();
                    menu = menu.item(PopupMenuItem::new(list.name.clone()).on_click(move |_, _, cx| {
                        panel.update(cx, |panel, cx| panel.move_to(&paths, &id, cx));
                    }));
                }
                let panel: Entity<CommitPanel> = panel.clone();
                let paths: Vec<String> = paths.clone();
                menu.separator().item(PopupMenuItem::new("New Changelist…").on_click(move |_, window, cx| {
                    let paths: Vec<String> = paths.clone();
                    panel.update(cx, |panel, cx| panel.new_changelist(paths, window, cx));
                }))
            });
    }
    if !untracked.is_empty() {
        menu = menu.item(PopupMenuItem::new("Add to .gitignore").on_click(move |_, _, cx| {
            let paths: Vec<String> = untracked.clone();
            model.update(cx, |model, cx| {
                model.execute("Ignoring…", None, move |workdir| add_to_ignore(workdir, &paths), cx).detach();
            });
        }));
    }
    menu.separator()
        .item(PopupMenuItem::new("Copy Path").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
        }))
        .item(PopupMenuItem::new("Show in Explorer").on_click(move |_, _, _| open_in_explorer(&file)))
}

fn section_menu(menu: PopupMenu, panel: &Entity<CommitPanel>, list: Option<usize>, cx: &App) -> PopupMenu {
    let create: PopupMenuItem = {
        let panel: Entity<CommitPanel> = panel.clone();
        PopupMenuItem::new("New Changelist…").on_click(move |_, window, cx| {
            panel.update(cx, |panel, cx| panel.new_changelist(Vec::new(), window, cx));
        })
    };
    let model: Entity<RepoModel> = panel.read(cx).model.clone();
    let lists: &[Changelist] = &model.read(cx).changelists.lists;
    let Some(changelist) = list.and_then(|list| lists.get(list)).cloned() else { return menu.item(create) };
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
    menu.item(create)
        .item(rename)
        .when(!changelist.is_active, |menu| {
            menu.item(edit("Set Active Changelist", Edit::Activate { id: id.clone() }))
        })
        .when(!is_only, |menu| menu.separator().item(edit("Delete, Move Files to Active", Edit::Delete { id })))
}

impl Render for CommitPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model: &RepoModel = self.model.read(cx);
        let included: usize = self.included(model).len();
        let is_busy: bool = model.busy.is_some();
        let operation: Option<Operation> = model.status.operation;
        let has_selection: bool = !self.selected.is_empty();
        let is_clean: bool = model.has_status && model.status.changes.is_empty();
        let has_message: bool = !self.message.read(cx).value().trim().is_empty();
        let has_conflicts: bool = has_conflicts(model);
        let can_commit: bool = !has_conflicts && has_message && (included > 0 || self.is_amend) && !is_busy;
        let source: Source = model.changelists.source;
        let pending: usize = model.changelists.pending;
        let subjects: Vec<String> = model
            .snapshot
            .order
            .iter()
            .filter(|&&index| model.snapshot.in_head(index))
            .map(|&index| &model.snapshot.commits[index as usize])
            .filter(|commit| !commit.is_merge())
            .take(12)
            .map(|commit| model.snapshot.subject(commit).to_owned())
            .collect();
        let history: Entity<TextareaState> = self.message.clone();
        let count: usize = self.rows.len();
        let panel: Entity<Self> = cx.entity();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(40.))
                    .px(px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Commit"),
            )
            .child(
                toolbar()
                    .child(icon_button("refresh-changes", "refresh-cw", "Refresh", true).on_click(cx.listener(
                        |this, _, _, cx| this.model.update(cx, |model, cx| model.refresh(cx)),
                    )))
                    .child(
                        icon_button("rollback", "undo-2", "Rollback…", has_selection)
                            .on_click(cx.listener(|this, _, window, cx| this.rollback(window, cx))),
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
                        icon_button("group-changes", "folder-tree", "Group by directory", true)
                            .when(!self.is_flat, |button| button.bg(rgb(SELECTION)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.is_flat = !this.is_flat;
                                this.rebuild(cx);
                            })),
                    ),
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
                    .context_menu(move |menu, window, cx| match panel.read(cx).context.clone() {
                        Some(MenuTarget::Files) => files_menu(menu, &panel, window, cx),
                        Some(MenuTarget::Section(list)) => section_menu(menu, &panel, list, cx),
                        None => section_menu(menu, &panel, None, cx),
                    }),
            )
            .when(source != Source::Own, |view| {
                let text: String = match (source, pending) {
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
                        .child(icon("link", px(12.), rgb(if pending > 0 { YELLOW } else { TEXT_FAINT })))
                        .child(div().flex_1().min_w_0().child(text)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .h(relative(0.34))
                    .min_h(px(180.))
                    .border_t_1()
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
                                    .on_click(cx.listener(|this, _, window, cx| this.toggle_amend(window, cx))),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("message-history")
                                    .ghost()
                                    .small()
                                    .child(icon("clock", px(15.), rgb(TEXT)))
                                    .tooltip("Recent commit messages")
                                    .dropdown_menu(move |menu, _, _| {
                                        subjects.iter().fold(menu.max_w(px(460.)), |menu, subject| {
                                            let history: Entity<TextareaState> = history.clone();
                                            let text: String = subject.clone();
                                            menu.item(PopupMenuItem::new(subject.clone()).on_click(move |_, window, cx| {
                                                let text: String = text.clone();
                                                history.update(cx, |message, cx| message.set_value(text, window, cx));
                                            }))
                                        })
                                    }),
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
                            .child(Textarea::new(&self.message).h(relative(1.))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("commit")
                                    .small()
                                    .primary()
                                    .label(if self.is_amend { "Amend Commit" } else { "Commit" })
                                    .disabled(!can_commit)
                                    .on_click(cx.listener(|this, _, window, cx| this.commit(false, window, cx))),
                            )
                            .child(
                                Button::new("commit-push")
                                    .small()
                                    .outline()
                                    .label("Commit and Push")
                                    .disabled(!can_commit)
                                    .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                            )
                            .child(div().flex_1())
                            .when(included > 0, |bar| {
                                bar.child(div().text_color(rgb(TEXT_FAINT)).child(count_label(included)))
                            }),
                    ),
            )
    }
}
