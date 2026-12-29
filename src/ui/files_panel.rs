use super::drops::{self, Answer};
use super::file_icons::file_icon;
use super::file_menu::{self, file_menu, new_entries};
use super::file_picker::{FilePicker, Files};
use super::layout::{SharedLayout, is_simple, layout, update_layout};
use super::model::{Document, ModelEvent, RepoModel, native_path};
use super::theme::*;
use super::widgets::{
    chevron, dragged_label, icon, icon_button, menu_button, panel_header, separator, toggle_button, toolbar,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Pixels, Point, Render, Rgba, ScrollHandle, ScrollStrategy,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, rgb, rgba, uniform_list,
};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::files::{self, Entry};
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

/// Whole directories can be picked by mistake.
pub const MAX_OPENED: usize = 30;

/// Time on a closed directory after which it opens for what is dragged.
const OPEN_DELAY: Duration = Duration::from_millis(700);
const DROP_TARGET: u32 = 0x3871e140;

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
    had_hidden: bool,
    ignored: FxHashSet<String>,
    kinds: FxHashMap<String, ChangeKind>,
    changed_directories: FxHashSet<String>,
    rows: Vec<Row>,
    selected: Option<String>,
    /// File to scroll to, once it is among the rows.
    wanted: Option<String>,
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
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl FilesPanel {
    pub fn new(model: Entity<RepoModel>, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| match event {
                ModelEvent::StatusChanged => this.refresh(cx),
                ModelEvent::Created(path) => this.reveal(path.clone(), cx),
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
            had_hidden: layout(cx).has_hidden_files,
            ignored: FxHashSet::default(),
            kinds: FxHashMap::default(),
            changed_directories: FxHashSet::default(),
            rows: Vec::new(),
            selected: None,
            wanted: None,
            focus: cx.focus_handle(),
            is_row_pressed: false,
            dropped_in: None,
            waiting: None,
            is_visible: false,
            is_stale: true,
            refresh_task: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        self.is_visible = is_visible;
        if is_visible && self.is_stale {
            self.refresh(cx);
        }
    }

    pub fn is_loading(&self) -> bool {
        self.refresh_task.is_some()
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
                if this.is_stale {
                    this.refresh(cx);
                }
            });
        }));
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
        if let Some(row) = self.rows.iter().position(|row| Some(&row.path) == self.wanted.as_ref()) {
            self.wanted = None;
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Selects a file that was just made, and opens the folders it is in.
    fn reveal(&mut self, path: String, cx: &mut Context<Self>) {
        let directory: &str = path.trim_end_matches('/').rfind('/').map_or("", |end| &path[..=end]);
        self.open.extend(files::directories_of(directory).map(str::to_owned));
        self.selected = Some(path.clone());
        self.wanted = Some(path);
        self.refresh(cx);
    }

    /// Keeps the selection and the open folders under their new names.
    fn follow(&mut self, from: &str, to: Option<&str>) {
        self.open = std::mem::take(&mut self.open).into_iter().filter_map(|path| moved(path, from, to)).collect();
        self.selected = self.selected.take().and_then(|path| moved(path, from, to));
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_secondary: bool = event.keystroke.modifiers.secondary(cx);
        let selected: String = self.selected.clone().unwrap_or_default();
        let has_selection: bool = !selected.is_empty();
        match event.keystroke.key.as_str() {
            "v" if is_secondary => file_menu::paste(&self.model, &selected, cx),
            "c" if is_secondary && has_selection => file_menu::copy(&self.model, &selected, false, cx),
            "x" if is_secondary && has_selection => file_menu::copy(&self.model, &selected, true, cx),
            "delete" if has_selection => file_menu::ask_delete(&self.model, &selected, window, cx),
            "f2" if has_selection => file_menu::ask_rename(&self.model, &selected, window, cx),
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
        if self.open.remove(directory) {
            self.rebuild(cx);
            return;
        }
        self.open.insert(directory.to_owned());
        self.rebuild(cx);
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
                this.rebuild(cx);
            });
        })
        .detach();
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

    fn click(&mut self, path: &str, is_directory: bool, cx: &mut Context<Self>) {
        self.selected = Some(path.to_owned());
        if is_directory {
            self.toggle(path, cx);
        } else {
            let document: Document = Document::File { path: path.to_owned() };
            self.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
        }
        cx.notify();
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
                false => Answer::Refused("Files go into a folder, or under the list for the root of the repository".into()),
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
        self.model.update(cx, |model, cx| {
            let is_move: bool = drops::is_move(&paths, &native_path(&model.workdir, &directory));
            model.drop_files(paths, directory, is_move, cx);
        });
        cx.notify();
    }

    fn color(&self, row: &Row) -> Rgba {
        if row.is_ignored { return rgb(IGNORED); }
        match self.kinds.get(&row.path) {
            Some(&kind) => change_color(kind),
            None if self.changed_directories.contains(&row.path) => change_color(ChangeKind::Modified),
            None => rgb(TEXT),
        }
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dropped_in: Option<&String> = self.dropped_in.as_ref().filter(|_| cx.has_active_drag());
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        range
            .filter_map(|index| Some((index, self.rows.get(index)?)))
            .map(|(index, row)| {
                let is_selected: bool = self.selected.as_ref() == Some(&row.path);
                let is_directory: bool = row.is_directory;
                let is_open: bool = is_directory && self.open.contains(&row.path);
                let path: String = row.path.clone();
                let context: String = row.path.clone();
                let label: String = row.name.clone();
                let document: Document = Document::File { path: row.path.clone() };
                let workdir: PathBuf = workdir.clone();
                let dragged: ExternalPaths = ExternalPaths([native_path(&workdir, &path)].into_iter().collect());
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
                    .when(is_selected, |row| row.bg(rgb(SELECTION)))
                    .when(!is_selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                    .when(dropped_in == Some(&row.path), |row| row.bg(rgba(DROP_TARGET)));
                let base = if is_directory {
                    let glyph: &str = if is_open { "folder-open" } else { "folder" };
                    let color: u32 = if row.is_ignored { IGNORED } else { FOLDER };
                    base.child(chevron(is_open)).child(icon(glyph, px(14.), rgb(color)))
                } else {
                    base.when(!self.was_flat, |row| row.child(div().flex_none().w(px(14.)))).child(file_icon(&row.name))
                };
                let directory: Option<&str> =
                    row.path.strip_suffix(&row.name).filter(|directory| self.was_flat && !directory.is_empty());
                base.child(div().truncate().text_color(self.color(row)).child(row.name.clone()))
                    .children(directory.map(|directory| {
                        let directory: String = directory.trim_end_matches('/').to_owned();
                        div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(directory)
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.click(&path, is_directory, cx)))
                    .on_drag(dragged, move |_, _, window, cx| {
                        drops::carry(vec![document.clone()], workdir.clone(), window, cx);
                        cx.new(|_| dragged_label(label.clone()))
                    })
                    .on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(context.clone());
                        this.is_row_pressed = true;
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
    FilePicker::new(files, "Open").take_first().open("Find files", window, cx, move |selection, _, cx| {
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_simple: bool = is_simple(cx);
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
            .child(panel_header("Files"))
            .child(
                toolbar()
                    .child(icon_button("refresh-files", "refresh-cw", "Refresh", true).on_click(cx.listener(
                        |this, _, _, cx| this.model.update(cx, |model, cx| model.refresh(cx)),
                    )))
                    .child(
                        menu_button("new-entry", icon("plus", px(16.), rgb(TEXT)))
                            .tooltip("New")
                            .dropdown_menu(move |menu, _, _| new_entries(menu, &made, "")),
                    )
                    .child(icon_button("find-files", "search", "Find files (Ctrl+P)", true).on_click(cx.listener(
                        |this, _, window, cx| find_files(&this.model, window, cx),
                    )))
                    .child(separator())
                    .child(toggle_button("hidden-files", "eye", "Show hidden files", self.had_hidden).on_click(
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
                        bar.child(toggle_button("group-files", "folder-tree", "Group by directory", !self.was_flat).on_click(
                            |_, _, cx| update_layout(cx, |layout| layout.is_files_flat = !layout.is_files_flat),
                        ))
                    })
                    .when(!is_simple && !self.was_flat, |bar| {
                        bar.child(
                            icon_button("expand-files", "chevrons-up-down", "Expand all", true)
                                .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
                        )
                        .child(icon_button("collapse-files", "chevrons-down-up", "Collapse all", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.open.clear();
                                this.rebuild(cx);
                            }),
                        ))
                    }),
            )
            .child(
                div()
                    .id("files")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        if !std::mem::take(&mut this.is_row_pressed) {
                            this.selected = None;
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
                        let path: String = state.selected.clone().unwrap_or_default();
                        file_menu(menu, &state.model.clone(), &path, None, window, cx)
                    }),
            )
    }
}
