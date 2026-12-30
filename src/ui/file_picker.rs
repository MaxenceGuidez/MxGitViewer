use super::layout::{is_simple, layout, update_layout};
use super::motion::{Slide, Unfold, tucked};
use super::theme::*;
use super::tree::{Located, Node, TreeRow, flat_rows, tree_rows};
use super::widgets::{
    button, checkbox, closes_from_title_bar, empty_state, icon, icon_button, path_icon, search_field, separator,
    toggle_button, TextButton,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::files;
use mx_git_viewer::git::status::{ChangeKind, FileChange, split_path};
use mx_git_viewer::language::{tr, tr_error};
use mx_git_viewer::text;
use rustc_hash::{FxHashMap, FxHashSet};
use mx_git_viewer::logs;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

type Answer = dyn Fn(Selection, &mut Window, &mut App);

/// File that can be selected.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub kind: Option<ChangeKind>,
}

impl Located for Entry {
    fn path(&self) -> &str {
        &self.path
    }
}

impl From<&FileChange> for Entry {
    fn from(change: &FileChange) -> Self {
        Self { path: change.path.clone(), kind: Some(change.kind) }
    }
}

/// Where the files of the dialog come from.
pub enum Files {
    /// Every file of the working tree that is not ignored, with the local changes that color them.
    Worktree { workdir: PathBuf, changes: Vec<FileChange> },
    Listed(Vec<Entry>),
}

pub struct Selection {
    pub files: Vec<String>,
    /// Same files, where a directory selected as a whole is one path with a trailing slash.
    pub paths: Vec<String>,
}

/// Dialog that lists files in a tree with a box for each file and directory.
pub struct FilePicker {
    confirm: SharedString,
    message: Option<SharedString>,
    is_danger: bool,
    /// Enter takes the first file found when none is selected.
    takes_first: bool,
    allows_none: bool,
    files: Files,
    /// Files, or directories with a trailing slash, selected at first.
    selected: Vec<String>,
}

impl FilePicker {
    pub fn new(files: Files, confirm: impl Into<SharedString>) -> Self {
        Self {
            confirm: confirm.into(),
            message: None,
            is_danger: false,
            takes_first: false,
            allows_none: false,
            files,
            selected: Vec::new(),
        }
    }

    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn selected(mut self, selected: Vec<String>) -> Self {
        self.selected = selected;
        self
    }

    pub fn danger(mut self) -> Self {
        self.is_danger = true;
        self
    }

    pub fn take_first(mut self) -> Self {
        self.takes_first = true;
        self
    }

    pub fn allow_none(mut self) -> Self {
        self.allows_none = true;
        self
    }

    pub fn open(
        self,
        title: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
        on_confirm: impl Fn(Selection, &mut Window, &mut App) + 'static,
    ) {
        let title: SharedString = title.into();
        let view: Entity<PickerView> = cx.new(|cx| PickerView::new(self, Rc::new(on_confirm), window, cx));
        let search: Entity<InputState> = view.read(cx).search.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let confirmed: Entity<PickerView> = view.clone();
            dialog
                .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.clone()))
                .w(px(640.))
                .margin_top(px(70.))
                .bg(rgb(RAISED))
                .on_ok(move |_, window, cx| {
                    // enter in the search must not lose any work
                    if !confirmed.read(cx).options.is_danger {
                        PickerView::submit(&confirmed, window, cx);
                    }
                    false
                })
                .child(view.clone())
        });
        search.update(cx, |search, cx| search.focus(window, cx));
    }
}

struct PickerView {
    options: FilePicker,
    on_confirm: Rc<Answer>,
    search: Entity<InputState>,
    entries: Vec<Entry>,
    /// Entries left by the search.
    found: Vec<usize>,
    selected: FxHashSet<usize>,
    /// Found and selected files under every directory.
    counts: FxHashMap<String, usize>,
    open: FxHashSet<String>,
    rows: Vec<TreeRow>,
    folding: Slide,
    unfold: Unfold,
    is_loading: bool,
    error: Option<SharedString>,
    scroll: UniformListScrollHandle,
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PickerView {
    fn new(mut options: FilePicker, on_confirm: Rc<Answer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search files")));
        let subscriptions: Vec<Subscription> = vec![cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.find(cx);
            }
        })];
        let source: Files = std::mem::replace(&mut options.files, Files::Listed(Vec::new()));
        let mut view: Self = Self {
            options,
            on_confirm,
            search,
            entries: Vec::new(),
            found: Vec::new(),
            selected: FxHashSet::default(),
            counts: FxHashMap::default(),
            open: FxHashSet::default(),
            rows: Vec::new(),
            folding: Slide::new(!layout(cx).is_picker_flat),
            unfold: Unfold::default(),
            is_loading: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            _load: None,
            _subscriptions: subscriptions,
        };
        match source {
            Files::Listed(entries) => {
                // short lists are easier to read open
                view.open = directories(&entries);
                view.set_entries(entries, cx);
            }
            Files::Worktree { workdir, changes } => view.load(workdir, changes, cx),
        }
        view
    }

    fn load(&mut self, workdir: PathBuf, changes: Vec<FileChange>, cx: &mut Context<Self>) {
        self.is_loading = true;
        let read: Task<anyhow::Result<Vec<Entry>>> = cx.background_executor().spawn(async move {
            let kinds: FxHashMap<&str, ChangeKind> =
                changes.iter().map(|change| (change.path.as_str(), change.kind)).collect();
            let files: Vec<String> = files::read_files(&workdir)?;
            Ok(files.into_iter().map(|path| Entry { kind: kinds.get(path.as_str()).copied(), path }).collect())
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let entries: anyhow::Result<Vec<Entry>> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.is_loading = false;
                match entries {
                    Ok(entries) => this.set_entries(entries, cx),
                    Err(error) => this.error = Some(tr_error(&format!("{error:#}")).into()),
                }
                cx.notify();
            });
        }));
    }

    fn set_entries(&mut self, mut entries: Vec<Entry>, cx: &mut Context<Self>) {
        // the order of the tree, so that it does not have to be sorted again
        entries.sort_by(|left, right| left.path.split('/').cmp(right.path.split('/')));
        let is_selected = |entry: &Entry| {
            self.options.selected.iter().any(|path| {
                let inside: Option<&str> = entry.path.strip_prefix(path.trim_end_matches('/'));
                inside.is_some_and(|inside| inside.is_empty() || inside.starts_with('/'))
            })
        };
        self.selected = (0..entries.len()).filter(|&index| is_selected(&entries[index])).collect();
        self.open.extend(
            self.selected.iter().flat_map(|&index| files::directories_of(&entries[index].path)).map(str::to_owned),
        );
        self.entries = entries;
        self.find(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    /// Applies the search: every word has to be in the path.
    fn find(&mut self, cx: &mut Context<Self>) {
        let query: String = self.query(cx);
        let words: Vec<&str> = query.split_whitespace().collect();
        let matches = |entry: &Entry| {
            if words.is_empty() { return true; }
            let path: String = entry.path.to_lowercase();
            words.iter().all(|word| path.contains(word))
        };
        self.found = (0..self.entries.len()).filter(|&index| matches(&self.entries[index])).collect();
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.count();
        self.rebuild(cx);
    }

    fn count(&mut self) {
        let mut counts: FxHashMap<String, usize> = FxHashMap::default();
        for &index in self.found.iter().filter(|index| self.selected.contains(index)) {
            for directory in files::directories_of(&self.entries[index].path) {
                match counts.get_mut(directory) {
                    Some(count) => *count += 1,
                    None => drop(counts.insert(directory.to_owned(), 1)),
                }
            }
        }
        self.counts = counts;
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let is_searching: bool = !self.query(cx).is_empty();
        self.rows = match layout(cx).is_picker_flat {
            true => flat_rows(&self.found),
            false => tree_rows(&self.entries, &self.found, &|path| is_searching || self.open.contains(path)),
        };
        cx.notify();
    }

    fn select(&mut self, files: impl IntoIterator<Item = usize>, is_selected: bool, cx: &mut Context<Self>) {
        for file in files {
            if is_selected { self.selected.insert(file); } else { self.selected.remove(&file); }
        }
        logs::action(format_args!("{} files are selected", self.selected.len()));
        self.count();
        cx.notify();
    }

    fn select_directory(&mut self, path: &str, is_selected: bool, cx: &mut Context<Self>) {
        let inside: Vec<usize> =
            self.found.iter().copied().filter(|&index| self.entries[index].path.starts_with(path)).collect();
        self.select(inside, is_selected, cx);
    }

    fn toggle_all(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.open = if is_open { directories(&self.entries) } else { FxHashSet::default() };
        self.rebuild(cx);
    }

    fn selection(&self) -> Selection {
        let mut indexes: Vec<usize> = self.selected.iter().copied().collect();
        indexes.sort_unstable();
        let files: Vec<String> = indexes.iter().map(|&index| self.entries[index].path.clone()).collect();
        let paths: Vec<String> = merged(&self.entries, &self.selected);
        Selection { files, paths }
    }

    fn can_submit(&self) -> bool {
        !self.is_loading && (self.options.allows_none || !self.selected.is_empty())
    }

    fn submit(view: &Entity<Self>, window: &mut Window, cx: &mut App) {
        view.update(cx, |view, cx| {
            if !view.options.takes_first || !view.selected.is_empty() || view.query(cx).is_empty() { return; }
            let query: String = view.query(cx);
            let word: &str = query.split_whitespace().last().unwrap_or_default();
            // a file found by its name comes before one found by its directory
            let is_named = |index: &usize| {
                split_path(&view.entries[*index].path).1.to_lowercase().contains(word)
            };
            let first: Option<usize> = view.found.iter().copied().find(is_named).or(view.found.first().copied());
            view.selected.extend(first);
        });
        let state: &Self = view.read(cx);
        if !state.can_submit() { return; }
        let (selection, on_confirm): (Selection, Rc<Answer>) = (state.selection(), state.on_confirm.clone());
        window.close_dialog(cx);
        on_confirm(selection, window, cx);
    }

    fn render_row(&self, index: usize, row: &TreeRow, cx: &mut Context<Self>) -> AnyElement {
        let base: Stateful<Div> = div()
            .id(index)
            .flex()
            .items_center()
            .h(TREE_ROW_HEIGHT)
            .w_full()
            .pl(px(8. + 16. * row.depth as f32))
            .pr(px(8.))
            .gap(px(6.))
            .rounded(px(5.))
            .hover(|style| style.bg(rgb(CONTROL_HOVER)));
        match &row.node {
            Node::Directory { path, label, count } => {
                let selected: usize = self.counts.get(path).copied().unwrap_or_default();
                let is_all: bool = selected == *count;
                let is_open: bool = self.open.contains(path) || !self.query(cx).is_empty();
                let (picked, toggled): (String, String) = (path.clone(), path.clone());
                base.child(self.unfold.chevron(index, is_open))
                    .child(checkbox(("directory", index), selected > 0, !is_all).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.select_directory(&picked, !is_all, cx);
                        },
                    )))
                    .child(icon("folder", px(14.), rgb(FOLDER)))
                    .child(div().truncate().child(label.clone()))
                    .child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(count.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let is_open: bool = !this.open.remove(&toggled);
                        if is_open {
                            this.open.insert(toggled.clone());
                        }
                        let before: usize = this.rows.len();
                        this.unfold.turn(index, is_open, cx);
                        this.rebuild(cx);
                        this.unfold.follow(before, this.rows.len());
                    }))
                    .into_any_element()
            }
            Node::File { index: file } => {
                let file: usize = *file;
                let entry: &Entry = &self.entries[file];
                let is_selected: bool = self.selected.contains(&file);
                let (directory, name): (&str, &str) = split_path(&entry.path);
                let color: Rgba = entry.kind.map_or(rgb(TEXT), change_color);
                let is_flat: bool = layout(cx).is_picker_flat;
                base.when(!is_flat, |row| row.child(div().flex_none().w(px(14.))))
                    .child(checkbox(("file", index), is_selected, false))
                    .child(path_icon(&entry.path))
                    .child(div().flex_none().text_color(color).child(name.to_owned()))
                    .when(is_flat, |row| {
                        let directory: String = directory.to_owned();
                        row.child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(directory))
                    })
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        let is_opening: bool = this.options.takes_first && event.click_count() == 2;
                        // the first click of a double one already changed the box
                        this.select([file], is_opening || !is_selected, cx);
                        if is_opening {
                            let view: Entity<Self> = cx.entity();
                            window.defer(cx, move |window, cx| Self::submit(&view, window, cx));
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count: usize = self.rows.len();
        self.unfold.draw(range, count, TREE_ROW_HEIGHT, window, |range| self.draw_rows(range, cx))
    }

    fn draw_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range.filter_map(|index| Some(self.render_row(index, self.rows.get(index)?, cx))).collect()
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let is_flat: bool = layout(cx).is_picker_flat;
        let bar: Div = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(div().flex_1().min_w_0().child(search_field(&self.search)));
        if is_simple(cx) { return bar; }
        bar.child(separator())
            .child(toggle_button("group-picker", "folder-tree", tr("Group by directory"), !is_flat).on_click(cx.listener(
                |this, _, _, cx| {
                    update_layout(cx, |layout| layout.is_picker_flat = !layout.is_picker_flat);
                    this.rebuild(cx);
                },
            )))
            .children(tucked(self.folding.toward(!is_flat, window, cx), [
                icon_button("expand-picker", "chevrons-up-down", tr("Expand all"), true)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all(true, cx))),
                icon_button("collapse-picker", "chevrons-down-up", tr("Collapse all"), true)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all(false, cx))),
            ]))
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let selected: usize = self.found.iter().filter(|index| self.selected.contains(index)).count();
        let is_all: bool = selected == self.found.len();
        let label: String = match self.selected.len() {
            0 => tr("No file selected").into(),
            1 => tr("1 file selected").into(),
            count => text!("{count} files selected", count),
        };
        let view: Entity<Self> = cx.entity();
        let confirm: TextButton = button("confirm", self.options.confirm.clone())
            .disabled(!self.can_submit())
            .on_click(move |_, window, cx| Self::submit(&view, window, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id("select-all")
                    .flex()
                    .items_center()
                    .pl(px(9.))
                    .gap(px(8.))
                    .child(checkbox("select-all-box", selected > 0, !is_all))
                    .child(div().text_color(rgb(TEXT_DIM)).child(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let found: Vec<usize> = this.found.clone();
                        this.select(found, !is_all, cx);
                    })),
            )
            .child(div().flex_1())
            .child(button("cancel", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
            .child(if self.options.is_danger { confirm.danger() } else { confirm.primary() })
    }
}

impl Render for PickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count: usize = self.rows.len();
        let notice: Option<SharedString> = match &self.error {
            Some(error) => Some(error.clone()),
            None if self.is_loading => Some(tr("Reading files…").into()),
            None if count == 0 => Some(tr("No files found").into()),
            None => None,
        };
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(closes_from_title_bar())
            .when_some(self.options.message.clone(), |body, message| {
                body.child(div().text_color(rgb(TEXT_DIM)).child(message))
            })
            .child(self.render_toolbar(window, cx))
            .child(
                div()
                    .relative()
                    .h(px(400.))
                    .p(px(4.))
                    .rounded(CONTROL_RADIUS)
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(ISLAND))
                    .map(|list| match notice {
                        Some(notice) => list.child(empty_state(notice)),
                        None => list
                            .child(
                                uniform_list("picker-rows", count, cx.processor(Self::render_rows))
                                    .size_full()
                                    .track_scroll(&self.scroll),
                            )
                            .child(Scrollbar::vertical(&self.scroll)),
                    }),
            )
            .child(self.render_footer(cx))
    }
}

fn directories(entries: &[Entry]) -> FxHashSet<String> {
    entries.iter().flat_map(|entry| files::directories_of(&entry.path)).map(str::to_owned).collect()
}

/// Selected files, with one path for every directory selected as a whole. Entries are in the order of the tree.
fn merged(entries: &[Entry], selected: &FxHashSet<usize>) -> Vec<String> {
    let mut partial: FxHashSet<&str> = FxHashSet::default();
    for (_, entry) in entries.iter().enumerate().filter(|(index, _)| !selected.contains(index)) {
        partial.extend(files::directories_of(&entry.path));
    }
    let mut paths: Vec<String> = Vec::new();
    for (_, entry) in entries.iter().enumerate().filter(|(index, _)| selected.contains(index)) {
        let whole: Option<&str> = files::directories_of(&entry.path).find(|directory| !partial.contains(directory));
        let path: &str = whole.unwrap_or(&entry.path);
        if paths.last().map(String::as_str) != Some(path) {
            paths.push(path.to_owned());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_directories_are_one_path() {
        let entries: Vec<Entry> = ["app/a.rs", "app/ui/b.rs", "app/ui/c.rs", "docs/d.md", "e.md"]
            .map(|path| Entry { path: path.to_owned(), kind: None })
            .into();
        let merged = |selected: &[usize]| merged(&entries, &selected.iter().copied().collect());
        assert_eq!(merged(&[1, 2, 4]), ["app/ui/", "e.md"]);
        assert_eq!(merged(&[0, 1, 2]), ["app/"]);
        assert_eq!(merged(&[0, 3]), ["app/a.rs", "docs/"]);
    }
}
