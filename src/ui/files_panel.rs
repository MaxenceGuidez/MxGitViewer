use super::drops::{self, Answer};
use super::file_icons::file_icon;
use super::file_menu::{self, entries_menu, file_menu, new_entries};
use super::file_picker::{FilePicker, Files};
use super::layout::{SharedLayout, is_simple, layout, update_layout};
use super::model::{Document, ModelEvent, RepoModel, native_path};
use super::motion::{Motion, Slide, Unfold, tucked};
use super::shortcuts::Shortcut;
use super::theme::*;
use super::widgets::{
    clicks, dragged_label, icon, icon_button, menu_button, panel_header, refresh_button, selected_row, separator, toggle_button, toolbar,
};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Render, Rgba, ScrollHandle, ScrollStrategy,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::files::{self, Entry};
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::language::tr;
use mx_git_viewer::text;
use rustc_hash::{FxHashMap, FxHashSet};
use mx_git_viewer::logs;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

/// Whole directories can be picked by mistake.
pub const MAX_OPENED: usize = 30;

/// Time on a closed directory after which it opens for what is dragged.
const OPEN_DELAY: Duration = Duration::from_millis(700);

#[derive(Clone, Debug)]
struct Row {
    depth: usize,
    /// Directories end with a slash.
    path: String,
    name: String,
    is_directory: bool,
    is_ignored: bool,
}

/// Content of the working directory. As a tree, only open directories are read.
pub struct FilesPanel {
    model: Entity<RepoModel>,
    directories: FxHashMap<String, Vec<Entry>>,
    open: FxHashSet<String>,
    /// Every file, read for the flat list only.
    files: Vec<String>,
    /// Options the rows were made with.
    was_flat: bool,
    folding: Slide,
    had_hidden: bool,
    ignored: FxHashSet<String>,
    kinds: FxHashMap<String, ChangeKind>,
    changed_directories: FxHashSet<String>,
    rows: Vec<Row>,
    /// Only rows on screen: nothing is deleted or moved unseen.
    selected: FxHashSet<String>,
    /// Last row clicked, which the selection extends from.
    anchor: Option<String>,
    /// Files to select and to scroll to, once they are among the rows.
    wanted: Vec<String>,
    /// Same for the one that the user looks for, or the closest folder that is still there.
    sought: Option<String>,
    focus: FocusHandle,
    /// The mouse went down on a row, not beside them.
    is_row_pressed: bool,
    /// Directory that files dragged from outside would go into. The root is empty.
    dropped_in: Option<String>,
    /// Opens the closed directory they stay on.
    waiting: Option<(String, Task<()>)>,
    is_visible: bool,
    is_stale: bool,
    refresh_task: Option<Task<()>>,
    motion: Motion,
    unfold: Unfold,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl FilesPanel {
    pub fn new(model: Entity<RepoModel>, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| match event {
                ModelEvent::StatusChanged => this.refresh(cx),
                ModelEvent::Activity => {
                    let is_on: bool = this.model.read(cx).is_refreshing();
                    this.motion.follow(is_on, |this| &mut this.motion, cx);
                }
                ModelEvent::Created(paths) => this.reveal(paths, cx),
                ModelEvent::Locate(path) => this.locate(path, cx),
                ModelEvent::Moved { from, to } => this.follow(from, to.as_deref()),
                _ => {}
            }),
            cx.observe_global::<SharedLayout>(|this, cx| {
                if this.had_hidden != layout(cx).has_hidden_files {
                    this.had_hidden = !this.had_hidden;
                    this.rebuild(cx);
                }
                if this.was_flat != layout(cx).is_files_flat {
                    this.was_flat = !this.was_flat;
                    this.rebuild(cx);
                    this.refresh(cx);
                }
            }),
        ];
        Self {
            model,
            directories: FxHashMap::default(),
            open: FxHashSet::default(),
            files: Vec::new(),
            was_flat: layout(cx).is_files_flat,
            folding: Slide::new(!layout(cx).is_files_flat),
            had_hidden: layout(cx).has_hidden_files,
            ignored: FxHashSet::default(),
            kinds: FxHashMap::default(),
            changed_directories: FxHashSet::default(),
            rows: Vec::new(),
            selected: FxHashSet::default(),
            anchor: None,
            wanted: Vec::new(),
            sought: None,
            focus: cx.focus_handle(),
            is_row_pressed: false,
            dropped_in: None,
            waiting: None,
            is_visible: false,
            is_stale: true,
            refresh_task: None,
            motion: Motion::default(),
            unfold: Unfold::default(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Puts the buttons in place at once.
    pub fn settle(&self, cx: &App) {
        self.folding.snap(!is_simple(cx) && !layout(cx).is_files_flat);
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        self.is_visible = is_visible;
        if is_visible && self.is_stale {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.is_stale = true;
        if !self.is_visible || self.refresh_task.is_some() { return; }
        self.is_stale = false;
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let mut wanted: Vec<String> = self.open.iter().cloned().collect();
        wanted.push(String::new());
        let is_flat: bool = self.was_flat;
        let read = cx.background_executor().spawn(async move {
            if is_flat { return (FxHashMap::default(), FxHashSet::default(), files::read_files(&workdir).ok()); }
            let directories: FxHashMap<String, Vec<Entry>> = wanted
                .into_iter()
                .filter_map(|directory| Some((directory.clone(), files::read_directory(&workdir, &directory).ok()?)))
                .collect();
            (directories, files::read_ignored(&workdir).unwrap_or_default(), None)
        });
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (directories, ignored, files) = read.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_task = None;
                if let Some(files) = files {
                    this.files = files;
                }
                if !is_flat {
                    // a directory opened meanwhile keeps the content it was opened with
                    this.directories.retain(|directory, _| this.open.contains(directory));
                    this.directories.extend(directories);
                    this.ignored = ignored;
                }
                this.rebuild(cx);
                match this.is_stale {
                    true => this.refresh(cx),
                    false => this.settle_sought(cx),
                }
                if this.refresh_task.is_none() {
                    this.model.update(cx, |model, cx| model.set_listing(false, cx));
                }
            });
        }));
        self.model.update(cx, |model, cx| model.set_listing(true, cx));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let changes: &[FileChange] = &self.model.read(cx).status.changes;
        self.kinds = changes.iter().map(|change| (change.path.clone(), change.kind)).collect();
        self.changed_directories = changes
            .iter()
            .flat_map(|change| files::directories_of(&change.path).map(str::to_owned))
            .collect();
        let mut rows: Vec<Row> = Vec::new();
        if self.was_flat {
            self.push_files(&mut rows);
        } else {
            self.push_directory("", 0, false, &mut rows);
        }
        self.rows = rows;
        if let Some(row) = self.rows.iter().position(|row| self.wanted.contains(&row.path)) {
            self.anchor = Some(self.rows[row].path.clone());
            self.selected = std::mem::take(&mut self.wanted).into_iter().collect();
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        if !self.selected.is_empty() {
            let selected: FxHashSet<String> = std::mem::take(&mut self.selected);
            self.selected = self.rows.iter().filter_map(|row| selected.get(&row.path).cloned()).collect();
        }
        cx.notify();
    }

    /// Selects files that were just made, and opens the folders they are in.
    fn reveal(&mut self, paths: &[String], cx: &mut Context<Self>) {
        for path in paths {
            let directory: &str = path.trim_end_matches('/').rfind('/').map_or("", |end| &path[..=end]);
            self.open.extend(files::directories_of(directory).map(str::to_owned));
        }
        self.wanted = paths.to_vec();
        self.refresh(cx);
    }

    /// Goes to a file or a folder, which opens.
    fn locate(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.had_hidden && path.split('/').any(|name| name.starts_with('.')) {
            update_layout(cx, |layout| layout.has_hidden_files = true);
        }
        self.open.extend(files::directories_of(path).map(str::to_owned));
        self.sought = Some(path.to_owned());
        self.refresh(cx);
    }

    fn settle_sought(&mut self, cx: &mut Context<Self>) {
        let Some(sought) = self.sought.take() else { return };
        let closest = std::iter::successors(Some(sought.as_str()), |path| {
            path.trim_end_matches('/').rfind('/').map(|end| &path[..=end])
        });
        for path in closest {
            let is_folder: bool = path.ends_with('/');
            // the flat list only has what is in the folder
            let is_there = |row: &Row| row.path == path || (self.was_flat && is_folder && row.path.starts_with(path));
            let Some(row) = self.rows.iter().position(is_there) else { continue };
            if self.rows[row].path == path {
                self.select_only(path);
            }
            self.scroll.scroll_to_item(row, if is_folder { ScrollStrategy::Top } else { ScrollStrategy::Center });
            return cx.notify();
        }
    }

    /// Keeps the selection and the open folders under their new names.
    fn follow(&mut self, from: &str, to: Option<&str>) {
        self.open = std::mem::take(&mut self.open).into_iter().filter_map(|path| moved(path, from, to)).collect();
        self.selected = std::mem::take(&mut self.selected).into_iter().filter_map(|path| moved(path, from, to)).collect();
        self.anchor = self.anchor.take().and_then(|path| moved(path, from, to));
    }

    fn select_only(&mut self, path: &str) {
        self.selected = FxHashSet::from_iter([path.to_owned()]);
        self.anchor = Some(path.to_owned());
    }

    /// Selection in the order of the rows, without what is inside of its own folders: it goes along with them.
    fn selection(&self) -> Vec<String> {
        let is_inside = |path: &str| {
            files::directories_of(path.trim_end_matches('/')).any(|directory| self.selected.contains(directory))
        };
        self.rows
            .iter()
            .filter(|row| self.selected.contains(&row.path) && !is_inside(&row.path))
            .map(|row| row.path.clone())
            .collect()
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &gpui::Keystroke = &event.keystroke;
        let Some(shortcut) = Shortcut::ALL.into_iter().find(|shortcut| shortcut.is_pressed(keystroke, cx)) else { return };
        let selected: Vec<String> = self.selection();
        let has_selection: bool = !selected.is_empty();
        match (shortcut, keystroke.key.as_str()) {
            (Shortcut::SelectAll, _) => {
                self.selected = self.rows.iter().map(|row| row.path.clone()).collect();
                cx.notify();
            }
            (Shortcut::Clipboard, "v") => {
                let place: &str = self.anchor.as_deref().filter(|_| has_selection).unwrap_or_default();
                file_menu::paste(&self.model, place, cx);
            }
            (Shortcut::Clipboard, "c") if has_selection => file_menu::copy(&self.model, &selected, false, cx),
            (Shortcut::Clipboard, "x") if has_selection => file_menu::copy(&self.model, &selected, true, cx),
            (Shortcut::Duplicate, _) if has_selection => file_menu::duplicate(&self.model, &selected, cx),
            (Shortcut::Delete, _) if has_selection => file_menu::ask_delete(&self.model, &selected, window, cx),
            (Shortcut::Rename, _) if selected.len() == 1 => file_menu::ask_rename(&self.model, &selected[0], window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn push_files(&self, rows: &mut Vec<Row>) {
        let is_present = |path: &&String| self.kinds.get(*path) != Some(&ChangeKind::Deleted);
        let is_shown = |path: &&String| self.had_hidden || !path.split('/').any(|name| name.starts_with('.'));
        rows.extend(self.files.iter().filter(is_present).filter(is_shown).map(|path| Row {
            depth: 0,
            path: path.clone(),
            name: path.rsplit('/').next().unwrap_or_default().to_owned(),
            is_directory: false,
            is_ignored: false,
        }));
    }

    fn push_directory(&self, directory: &str, depth: usize, is_ignored: bool, rows: &mut Vec<Row>) {
        for entry in self.directories.get(directory).into_iter().flatten() {
            if entry.is_hidden && !self.had_hidden { continue; }
            let slash: &str = if entry.is_directory { "/" } else { "" };
            let path: String = format!("{directory}{}{slash}", entry.name);
            let is_ignored: bool = is_ignored || self.ignored.contains(&path);
            let is_open: bool = entry.is_directory && self.open.contains(&path);
            rows.push(Row {
                depth,
                path: path.clone(),
                name: entry.name.clone(),
                is_directory: entry.is_directory,
                is_ignored,
            });
            if is_open {
                self.push_directory(&path, depth + 1, is_ignored, rows);
            }
        }
    }

    fn toggle(&mut self, directory: &str, cx: &mut Context<Self>) {
        let is_open: bool = !self.open.contains(directory);
        if let Some(row) = self.rows.iter().position(|row| row.path == directory) {
            self.unfold.turn(row, is_open, cx);
        }
        if !is_open {
            self.open.remove(directory);
            return self.unfold_rows(cx);
        }
        self.open.insert(directory.to_owned());
        self.unfold_rows(cx);
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let directory: String = directory.to_owned();
        let wanted: String = directory.clone();
        let read = cx.background_executor().spawn(async move { files::read_directory(&workdir, &wanted) });
        cx.spawn(async move |this, cx| {
            let entries: anyhow::Result<Vec<Entry>> = read.await;
            let _ = this.update(cx, |this, cx| {
                match entries {
                    Ok(entries) => {
                        this.directories.insert(directory, entries);
                    }
                    Err(error) => this.model.update(cx, |model, cx| model.notice(format!("{error:#}"), true, cx)),
                }
                this.unfold_rows(cx);
            });
        })
        .detach();
    }

    /// Makes the rows again after a directory was opened or closed.
    fn unfold_rows(&mut self, cx: &mut Context<Self>) {
        let before: usize = self.rows.len();
        self.rebuild(cx);
        self.unfold.follow(before, self.rows.len());
    }

    /// Opens every directory holding files that are not ignored.
    fn expand_all(&mut self, cx: &mut Context<Self>) {
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let read = cx.background_executor().spawn(async move {
            let files: Vec<String> = files::read_files(&workdir).unwrap_or_default();
            files.iter().flat_map(|path| files::directories_of(path)).map(str::to_owned).collect::<FxHashSet<String>>()
        });
        cx.spawn(async move |this, cx| {
            let directories: FxHashSet<String> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.open.extend(directories);
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn click(&mut self, path: &str, is_directory: bool, event: &ClickEvent, cx: &mut Context<Self>) {
        let modifiers: gpui::Modifiers = event.modifiers();
        logs::action(format_args!("{} {path}", clicks(event.click_count())));
        cx.notify();
        if modifiers.shift {
            let place_of = |path: &str| self.rows.iter().position(|row| row.path == path);
            let Some(clicked) = place_of(path) else { return };
            let anchor: usize = self.anchor.as_deref().and_then(place_of).unwrap_or(clicked);
            let rows: &[Row] = &self.rows[anchor.min(clicked)..=anchor.max(clicked)];
            self.selected = rows.iter().map(|row| row.path.clone()).collect();
            return;
        }
        if modifiers.secondary(cx) {
            if self.selected.remove(path) {
                // a folder takes along everything in it, this one too
                files::directories_of(path).for_each(|directory| _ = self.selected.remove(directory));
            } else {
                self.selected.insert(path.to_owned());
            }
            self.anchor = Some(path.to_owned());
            return;
        }
        self.select_only(path);
        if is_directory {
            self.toggle(path, cx);
        } else {
            let document: Document = Document::File { path: path.to_owned() };
            self.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
        }
    }

    fn row_at(&self, position: Point<Pixels>) -> Option<&Row> {
        let list: &ScrollHandle = &self.scroll.0.borrow().base_handle;
        if !list.bounds().contains(&position) { return None; }
        self.rows.get(((position.y - list.bounds().top() - list.offset().y) / TREE_ROW_HEIGHT) as usize)
    }

    /// Tells what files dragged from outside would do here.
    fn drag_over(&mut self, event: &DragMoveEvent<ExternalPaths>, cx: &mut Context<Self>) {
        let position: Point<Pixels> = event.event.position;
        let mut directory: Option<String> = None;
        if event.bounds.contains(&position) {
            let row: Option<&Row> = self.row_at(position);
            let model: &RepoModel = self.model.read(cx);
            let (path, name): (String, String) = match row {
                Some(row) => (row.path.clone(), row.name.clone()),
                None => (String::new(), model.name.to_string()),
            };
            let answer: Answer = match row.is_none_or(|row| row.is_directory) {
                true => drops::answer_of(&native_path(&model.workdir, &path), name, event.drag(cx).paths()),
                false => Answer::Refused(tr("Files go into a folder, or under the list for the root of the repository").into()),
            };
            directory = (!matches!(answer, Answer::Refused(_))).then_some(path);
            drops::answer(answer);
        }
        if self.dropped_in == directory { return; }
        self.waiting = directory.clone().filter(|path| !path.is_empty() && !self.open.contains(path)).map(|path| {
            let wanted: String = path.clone();
            let wait: Task<()> = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(OPEN_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    if cx.has_active_drag() && !this.open.contains(&wanted) {
                        this.toggle(&wanted, cx);
                    }
                });
            });
            (path, wait)
        });
        self.dropped_in = directory;
        cx.notify();
    }

    fn drop_files(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.waiting = None;
        let Some(directory) = self.dropped_in.take() else { return };
        let paths: Vec<PathBuf> = paths.paths().to_vec();
        logs::action(format_args!("Drop {} files in “{directory}”: {paths:?}", paths.len()));
        self.model.update(cx, |model, cx| {
            let is_move: bool = drops::is_move(&paths, &native_path(&model.workdir, &directory));
            model.drop_files(paths, directory, is_move, cx);
        });
        cx.notify();
    }

    fn color(&self, row: &Row, cx: &App) -> Rgba {
        if row.is_ignored { return rgb(IGNORED); }
        match self.kinds.get(&row.path) {
            Some(&kind) => change_color(kind, cx),
            None if self.changed_directories.contains(&row.path) => change_color(ChangeKind::Modified, cx),
            None => rgb(TEXT),
        }
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count: usize = self.rows.len();
        self.unfold.draw(range, count, TREE_ROW_HEIGHT, window, |range| self.draw_rows(range, cx))
    }

    fn draw_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dropped_in: Option<&String> = self.dropped_in.as_ref().filter(|_| cx.has_active_drag());
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let is_selected_at = |index: usize| self.rows.get(index).is_some_and(|row| self.selected.contains(&row.path));
        let selection: Vec<PathBuf> = match range.clone().any(is_selected_at) {
            true => self.selection().iter().map(|path| native_path(&workdir, path)).collect(),
            false => Vec::new(),
        };
        range
            .filter_map(|index| Some((index, self.rows.get(index)?)))
            .map(|(index, row)| {
                let is_selected: bool = is_selected_at(index);
                let is_directory: bool = row.is_directory;
                let is_open: bool = is_directory && self.open.contains(&row.path);
                let path: String = row.path.clone();
                let context: String = row.path.clone();
                let workdir: PathBuf = workdir.clone();
                let dragged: ExternalPaths = ExternalPaths(match is_selected {
                    true => selection.iter().cloned().collect(),
                    false => [native_path(&workdir, &path)].into_iter().collect(),
                });
                let label: String = match dragged.paths().len() {
                    0 | 1 => row.name.clone(),
                    count => text!("{count} items", count),
                };
                let base = div()
                    .id(index)
                    .flex()
                    .items_center()
                    .h(TREE_ROW_HEIGHT)
                    .w_full()
                    .pl(px(8. + 16. * row.depth as f32))
                    .pr(px(8.))
                    .gap(px(5.))
                    .rounded(px(5.))
                    .map(|row| match is_selected {
                        true => selected_row(row, index > 0 && is_selected_at(index - 1), is_selected_at(index + 1)),
                        false => row.hover(|style| style.bg(rgb(HOVER))),
                    })
                    .when(dropped_in == Some(&row.path), |row| row.bg(rgba(DROP_TARGET)));
                let base = if is_directory {
                    let glyph: &str = if is_open { "folder-open" } else { "folder" };
                    let color: Color = if row.is_ignored { IGNORED } else { FOLDER };
                    base.child(self.unfold.chevron(index, is_open)).child(icon(glyph, px(14.), rgb(color)))
                } else {
                    base.when(!self.was_flat, |row| row.child(div().flex_none().w(px(14.)))).child(file_icon(&row.name))
                };
                let directory: Option<&str> =
                    row.path.strip_suffix(&row.name).filter(|directory| self.was_flat && !directory.is_empty());
                base.child(div().truncate().text_color(self.color(row, cx)).child(row.name.clone()))
                    .children(directory.map(|directory| {
                        let directory: String = directory.trim_end_matches('/').to_owned();
                        div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(directory)
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| this.click(&path, is_directory, event, cx)))
                    .on_drag(dragged, move |dragged, _, window, cx| {
                        let document = |path: &PathBuf| Document::File { path: path.to_string_lossy().into_owned() };
                        drops::carry(dragged.paths().iter().map(document).collect(), workdir.clone(), window, cx);
                        cx.new(|_| dragged_label(label.clone()))
                    })
                    .on_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.is_row_pressed = true;
                        if event.button == MouseButton::Right {
                            logs::action(format_args!("Right click on {context}"));
                        }
                        // a click decides once the button is up: these rows can be dragged together
                        let is_extended: bool = event.modifiers.shift || event.modifiers.secondary(cx);
                        if this.selected.contains(&context) || (is_extended && event.button == MouseButton::Left) { return; }
                        this.select_only(&context);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// Opens the files picked in a dialog.
pub fn find_files(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let files: Files = Files::Worktree { workdir: state.workdir.clone(), changes: state.status.changes.clone() };
    let model: Entity<RepoModel> = model.clone();
    FilePicker::new(files, tr("Open")).take_first().offer_ignored().open(tr("Find files"), window, cx, move |selection, _, cx| {
        model.update(cx, |_, cx| {
            for path in selection.files.into_iter().take(MAX_OPENED) {
                cx.emit(ModelEvent::Open(Document::File { path }));
            }
        });
    });
}

/// Path of something after a move of `from`, which can be a folder it is in. None once it is deleted.
pub fn moved(path: String, from: &str, to: Option<&str>) -> Option<String> {
    let is_concerned: bool = path == from || (from.ends_with('/') && path.starts_with(from));
    if !is_concerned { return Some(path); }
    to.map(|to| format!("{to}{}", &path[from.len()..]))
}

impl Render for FilesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_simple: bool = is_simple(cx);
        let folding: f32 = self.folding.toward(!is_simple && !self.was_flat, window, cx);
        let count: usize = self.rows.len();
        let panel: Entity<Self> = cx.entity();
        let made: Entity<RepoModel> = self.model.clone();
        let is_root_dropped_in: bool = self.dropped_in.as_deref() == Some("") && cx.has_active_drag();
        div()
            .flex()
            .flex_col()
            .size_full()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _, cx| this.drag_over(event, cx)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.drop_files(paths, cx)))
            .child(panel_header(tr("Files")))
            .child(
                toolbar()
                    .child(refresh_button("refresh-files", &self.motion, &self.model))
                    .child(
                        menu_button("new-entry", icon("plus", px(16.), rgb(TEXT)))
                            .tooltip(tr("New"))
                            .dropdown_menu(move |menu, _, _| new_entries(menu, &made, "")),
                    )
                    .child(icon_button("find-files", "search", tr("Find files (Ctrl+P)"), true).on_click(cx.listener(
                        |this, _, window, cx| find_files(&this.model, window, cx),
                    )))
                    .when(!is_simple, |bar| {
                        let button: gpui::Stateful<gpui::Div> =
                            icon_button("search-text", "text-search", tr("Search in every file (Ctrl+Shift+F)"), true);
                        bar.child(button.on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |_, cx| cx.emit(ModelEvent::TextSearch));
                        })))
                    })
                    .child(separator())
                    .child(toggle_button("hidden-files", "eye", tr("Show hidden files"), self.had_hidden).on_click(
                        move |_, _, cx| {
                            update_layout(cx, |layout| {
                                let choice: &mut bool = match is_simple {
                                    true => &mut layout.has_hidden_files_when_simple,
                                    false => &mut layout.has_hidden_files,
                                };
                                *choice = !*choice;
                            });
                        },
                    ))
                    .when(!is_simple, |bar| {
                        bar.child(toggle_button("group-files", "folder-tree", tr("Group by directory"), !self.was_flat).on_click(
                            |_, _, cx| update_layout(cx, |layout| layout.is_files_flat = !layout.is_files_flat),
                        ))
                    })
                    .children(tucked(folding, [
                        icon_button("expand-files", "chevrons-up-down", tr("Expand all"), true)
                            .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
                        icon_button("collapse-files", "chevrons-down-up", tr("Collapse all"), true).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.open.clear();
                                this.rebuild(cx);
                            },
                        )),
                    ])),
            )
            .child(
                div()
                    .id("files")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        if !std::mem::take(&mut this.is_row_pressed) {
                            this.selected.clear();
                            this.anchor = None;
                            cx.notify();
                        }
                    }))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.))
                    .when(is_root_dropped_in, |area| area.bg(rgba(DROP_TARGET)))
                    .child(
                        uniform_list("file-rows", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll))
                    .context_menu(move |menu, window, cx| {
                        let state: &Self = panel.read(cx);
                        let (model, mut paths): (Entity<RepoModel>, Vec<String>) = (state.model.clone(), state.selection());
                        if paths.len() > 1 { return entries_menu(menu, &model, paths, window, cx); }
                        file_menu(menu, &model, &paths.pop().unwrap_or_default(), None, window, cx)
                    }),
            )
    }
}
