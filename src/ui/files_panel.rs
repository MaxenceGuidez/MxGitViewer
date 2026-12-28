use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{chevron, file_icon, icon, icon_button, open_in_explorer, panel_header, toolbar};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    Rgba, ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::files::{self, Entry};
use mx_git_viewer::git::log::Filter;
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::Range;
use std::path::PathBuf;

#[derive(Clone, Debug)]
struct Row {
    depth: usize,
    /// Directories end with a slash.
    path: String,
    name: String,
    is_directory: bool,
    is_ignored: bool,
}

/// Tree of the working directory. Only open directories are read.
pub struct FilesPanel {
    model: Entity<RepoModel>,
    directories: FxHashMap<String, Vec<Entry>>,
    open: FxHashSet<String>,
    ignored: FxHashSet<String>,
    kinds: FxHashMap<String, ChangeKind>,
    changed_directories: FxHashSet<String>,
    rows: Vec<Row>,
    selected: Option<String>,
    /// File of the viewer tab.
    current: Option<String>,
    revealed: Option<String>,
    is_visible: bool,
    is_stale: bool,
    refresh_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl FilesPanel {
    pub fn new(model: Entity<RepoModel>, cx: &mut Context<Self>) -> Self {
        let subscription: Subscription = cx.subscribe(&model, |this, _, event, cx| {
            if matches!(event, ModelEvent::StatusChanged) {
                this.refresh(cx);
            }
        });
        Self {
            model,
            directories: FxHashMap::default(),
            open: FxHashSet::default(),
            ignored: FxHashSet::default(),
            kinds: FxHashMap::default(),
            changed_directories: FxHashSet::default(),
            rows: Vec::new(),
            selected: None,
            current: None,
            revealed: None,
            is_visible: false,
            is_stale: true,
            refresh_task: None,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        }
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        self.is_visible = is_visible;
        if is_visible && self.is_stale {
            self.refresh(cx);
        }
    }

    pub fn set_current(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.current = path;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.is_stale = true;
        if !self.is_visible || self.refresh_task.is_some() { return; }
        self.is_stale = false;
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let mut wanted: Vec<String> = self.open.iter().cloned().collect();
        wanted.push(String::new());
        let read = cx.background_executor().spawn(async move {
            let directories: FxHashMap<String, Vec<Entry>> = wanted
                .into_iter()
                .filter_map(|directory| Some((directory.clone(), files::read_directory(&workdir, &directory).ok()?)))
                .collect();
            (directories, files::read_ignored(&workdir).unwrap_or_default())
        });
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (directories, ignored) = read.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_task = None;
                // a directory opened meanwhile keeps the content it was opened with
                this.directories.retain(|directory, _| this.open.contains(directory));
                this.directories.extend(directories);
                this.ignored = ignored;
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
            .flat_map(|change| change.path.match_indices('/').map(|(end, _)| change.path[..=end].to_owned()))
            .collect();
        let mut rows: Vec<Row> = Vec::new();
        self.push_directory("", 0, false, &mut rows);
        self.rows = rows;
        if let Some(path) = &self.revealed
            && let Some(row) = self.rows.iter().position(|row| row.path == *path)
        {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
            self.selected = self.revealed.take();
        }
        cx.notify();
    }

    fn push_directory(&self, directory: &str, depth: usize, is_ignored: bool, rows: &mut Vec<Row>) {
        for entry in self.directories.get(directory).into_iter().flatten() {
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

    fn reveal_current(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current.clone() else { return };
        self.open.extend(path.match_indices('/').map(|(end, _)| path[..=end].to_owned()));
        self.revealed = Some(path);
        self.refresh(cx);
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

    fn color(&self, row: &Row) -> Rgba {
        if row.is_ignored { return rgb(IGNORED); }
        match self.kinds.get(&row.path) {
            Some(&kind) => change_color(kind),
            None if self.changed_directories.contains(&row.path) => change_color(ChangeKind::Modified),
            None => rgb(TEXT),
        }
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|index| Some((index, self.rows.get(index)?)))
            .map(|(index, row)| {
                let is_selected: bool = self.selected.as_ref() == Some(&row.path);
                let is_directory: bool = row.is_directory;
                let is_open: bool = is_directory && self.open.contains(&row.path);
                let path: String = row.path.clone();
                let context: String = row.path.clone();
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
                    .when(!is_selected, |row| row.hover(|style| style.bg(rgb(HOVER))));
                let base = if is_directory {
                    let glyph: &str = if is_open { "folder-open" } else { "folder" };
                    let color: u32 = if row.is_ignored { IGNORED } else { 0xb4b8bf };
                    base.child(chevron(is_open)).child(icon(glyph, px(14.), rgb(color)))
                } else {
                    base.child(div().flex_none().w(px(14.))).child(file_icon(&row.name))
                };
                base.child(div().truncate().text_color(self.color(row)).child(row.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.click(&path, is_directory, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        this.selected = Some(context.clone());
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

fn entry_menu(menu: PopupMenu, model: &Entity<RepoModel>, path: &str, cx: &gpui::App) -> PopupMenu {
    let is_directory: bool = path.ends_with('/');
    let state: &RepoModel = model.read(cx);
    let file: PathBuf = state.workdir.join(path.trim_end_matches('/').replace('/', std::path::MAIN_SEPARATOR_STR));
    let open = |label: &'static str, document: Document| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let document: Document = document.clone();
            model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
        })
    };
    let mut menu: PopupMenu = menu;
    if !is_directory {
        menu = menu.item(open("Open", Document::File { path: path.to_owned() }));
        if let Some(change) = state.change_of(path) {
            menu = menu.item(open("Show Diff", Document::Diff { source: DiffSource::Worktree, change: change.clone() }));
        }
        menu = menu.separator();
    }
    let model: Entity<RepoModel> = model.clone();
    let copied: String = path.trim_end_matches('/').to_owned();
    let filtered: String = copied.clone();
    menu.item(PopupMenuItem::new("Show in History").on_click(move |_, _, cx| {
        model.update(cx, |model, cx| {
            let filter: Filter = Filter { path: Some(filtered.clone()), ..model.filter.clone() };
            model.set_filter(filter, cx);
            cx.emit(ModelEvent::Reveal);
        });
    }))
    .item(PopupMenuItem::new("Copy Path").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
    }))
    .item(PopupMenuItem::new("Show in Explorer").on_click(move |_, _, _| open_in_explorer(&file)))
}

impl Render for FilesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count: usize = self.rows.len();
        let has_open: bool = !self.open.is_empty();
        let panel: Entity<Self> = cx.entity();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(panel_header("Files"))
            .child(
                toolbar()
                    .child(icon_button("refresh-files", "refresh-cw", "Refresh", true).on_click(cx.listener(
                        |this, _, _, cx| this.model.update(cx, |model, cx| model.refresh(cx)),
                    )))
                    .child(
                        icon_button("reveal-file", "locate", "Select the opened file", self.current.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.reveal_current(cx))),
                    )
                    .child(icon_button("collapse-files", "chevrons-down-up", "Collapse all", has_open).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open.clear();
                            this.rebuild(cx);
                        }),
                    )),
            )
            .child(
                div()
                    .id("files")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.))
                    .child(
                        uniform_list("file-rows", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll))
                    .context_menu(move |menu, _, cx| {
                        let state: &Self = panel.read(cx);
                        match state.selected.clone() {
                            Some(path) => entry_menu(menu, &state.model, &path, cx),
                            None => menu.label("Select a file"),
                        }
                    }),
            )
    }
}
