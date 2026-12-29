use super::diff_lines::{BlockBox, BoxKind, Boxes, Comments, FoundRows, LINE_HEIGHT, LineRow, Mark, Middle, RowLook, Shaper};
use super::file_editor::{FileEditor, FileEditorEvent, strip};
use super::highlight::Syntax;
use super::image_view::{self, Picture, Pictures};
use super::inclusion::Inclusion;
use super::layout::is_simple;
use super::markdown_view::{Pages, Source, Twins, is_markdown};
use super::model::{Document, ModelEvent, RepoModel};
use super::search_bar::{Criteria, Found, SearchBar, SearchEvent};
use super::theme::*;
use super::widgets::{checkbox, empty_state, icon, icon_button, separator, toolbar, weight};
use crate::memory;
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Point, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::resizable::{h_resizable, resizable_panel};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::filesystem::text::{self, NotEditable, TextFile};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::contents::{self, Version};
use mx_git_viewer::git::diff::{self, DiffRow, DiffSource, FileDiff, RowKey, RowKind};
use mx_git_viewer::git::line_changes::Committed;
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::images;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Advance of a character of the mono font at the interface size.
const CHARACTER_WIDTH: f32 = 7.8;

/// Empty rows that let the last line leave the bottom of the panel.
pub const END_GAP_ROWS: usize = 5;

/// Kept free at the end of a bar, under the choice of the view.
const SELECTOR_ROOM: Pixels = px(96.);
/// Kept free on the right of a match.
const MATCH_ROOM: Pixels = px(140.);
/// A longer selection is not something to look for.
const MAX_WORDS: usize = 200;
const MIN_SIDE_WIDTH: Pixels = px(160.);

/// Pause in the typing after which the page beside is drawn again.
const PAGE_DELAY: Duration = Duration::from_millis(150);

/// Ways to see a file that is more than its text, for every type of file that has a preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Editor,
    /// Text on the left, result on the right.
    Split,
    Preview,
}

impl View {
    /// Every one, with its icon and its name.
    const CHOICES: [(Self, &str, &str); 3] = [
        (Self::Editor, "view-editor", "Editor"),
        (Self::Split, "view-split", "Editor and preview"),
        (Self::Preview, "view-preview", "Preview"),
    ];
}

/// Search in what is on screen. Kept once closed, for the next time.
struct Search {
    bar: Entity<SearchBar>,
    is_open: bool,
    /// For the lines that no editor holds.
    rows: Option<FoundRows>,
    /// Pages are read in the background, and change with the text beside them.
    pages: Vec<Subscription>,
    _events: Subscription,
}

struct Loaded {
    diff: FileDiff,
    /// Changed rows, in order.
    keys: Vec<RowKey>,
    widest: usize,
    /// What the colors of a line depend on, besides its text.
    comments: Comments,
    /// Said in place of the lines.
    notice: Option<String>,
}

/// Text of a document.
enum Body {
    /// A file, with its committed version.
    Editor(TextFile, Option<Arc<Committed>>),
    /// A diff, or a file that cannot be edited.
    Rows(Loaded, Option<NotEditable>),
}

/// What the text of a document gives once it is drawn.
enum Visual {
    Images(Pictures),
    Pages([Option<Source>; 2], Option<Twins>),
}

/// What a document is read as. Only what its view shows is there.
struct Content {
    body: Option<Body>,
    visual: Option<Result<Visual>>,
}

/// Tab of the viewer: a side-by-side diff, or a file of the working tree.
pub struct DiffPanel {
    model: Entity<RepoModel>,
    pub document: Document,
    loaded: Option<Arc<Loaded>>,
    /// In place of `loaded` for files. Kept in every view, with its edits.
    editor: Option<Entity<FileEditor>>,
    /// Why the file is only displayed.
    not_editable: Option<NotEditable>,
    pictures: Option<Pictures>,
    pages: Option<Pages>,
    visual_error: Option<String>,
    view: View,
    /// View that the content was read for.
    drawn: View,
    error: Option<String>,
    horizontal: Pixels,
    block: usize,
    /// Last row toggled, where a shift click starts from.
    anchor: Option<usize>,
    /// Line of the working tree to go to, once the diff is read.
    wanted: Option<usize>,
    /// Row that stands out, after `wanted`.
    selected: Option<usize>,
    search: Option<Search>,
    shaper: Shaper,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// Editors are made once their file is read, away from any window.
    window: AnyWindowHandle,
    task: Option<Task<()>>,
    page_task: Option<Task<()>>,
    is_visible: bool,
    /// The working tree changed while the tab was hidden.
    is_stale: bool,
    _subscriptions: Vec<Subscription>,
}

impl DiffPanel {
    pub fn new(model: Entity<RepoModel>, document: Document, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            // nothing watches the folders outside of the repository
            cx.observe_window_activation(window, |this, window, cx| {
                if this.document.is_outside() && window.is_window_active() {
                    this.follow_worktree(cx);
                }
            }),
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::StatusChanged) {
                    this.follow_worktree(cx);
                }
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.on_release(|this, cx| {
                if let Some(pictures) = this.pictures.take() {
                    image_view::release(&pictures, None, cx);
                }
                if let Some(pages) = this.pages.take() {
                    pages.release(cx);
                }
                give_back(this.loaded.take(), cx);
            }),
        ];
        let view: View = match (&document, images::is_image(document.path())) {
            (_, true) => View::Preview,
            (Document::File { path }, _) if is_markdown(path) => View::Preview,
            // changes are easier to tell from the source
            _ => View::Editor,
        };
        let mut panel: Self = Self {
            model,
            document,
            loaded: None,
            editor: None,
            not_editable: None,
            pictures: None,
            pages: None,
            visual_error: None,
            view,
            drawn: view,
            error: None,
            horizontal: px(0.),
            block: 0,
            anchor: None,
            wanted: None,
            selected: None,
            search: None,
            shaper: Shaper::default(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            window: window.window_handle(),
            task: None,
            page_task: None,
            is_visible: true,
            is_stale: false,
            _subscriptions: subscriptions,
        };
        panel.load(true, cx);
        panel
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        let was_visible: bool = std::mem::replace(&mut self.is_visible, is_visible);
        if !is_visible {
            self.shaper.clear();
        }
        if is_visible && (self.is_stale || !was_visible && self.document.is_outside()) {
            self.follow_worktree(cx);
        }
        if let Some(editor) = self.editor.as_ref().filter(|_| !is_visible) {
            editor.update(cx, |editor, cx| editor.save(cx));
        }
    }

    /// Saves the edits of a tab about to be closed. Returns whether nothing would be lost.
    pub fn save_now(&self, cx: &mut App) -> bool {
        self.editor.as_ref().is_none_or(|editor| editor.update(cx, |editor, cx| editor.save_now(cx)))
    }

    /// Goes on with a file that has another path.
    pub fn follow_file(&mut self, path: String, cx: &mut Context<Self>) {
        match &mut self.document {
            Document::File { path: old } => *old = path.clone(),
            Document::Diff { source: DiffSource::Worktree, change } => change.path = path.clone(),
            // history keeps the names it had
            Document::Diff { .. } => return,
        }
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.set_path(path, cx));
        }
        if !self.has_views() {
            self.view = if images::is_image(self.document.path()) { View::Preview } else { View::Editor };
        }
        self.follow_worktree(cx);
    }

    fn has_views(&self) -> bool {
        is_markdown(self.document.path()) || images::is_vector(self.document.path())
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view == view { return; }
        self.view = view;
        self.load(false, cx);
        cx.notify();
    }

    fn follow_worktree(&mut self, cx: &mut Context<Self>) {
        self.is_stale = !self.is_visible;
        if self.is_stale { return; }
        match &mut self.document {
            Document::Diff { source: DiffSource::Worktree, change } => {
                *change = self.model.read(cx).change_of(&change.path).cloned().unwrap_or_else(|| FileChange {
                    // committed or rolled back
                    path: change.path.clone(),
                    old_path: None,
                    kind: ChangeKind::Modified,
                });
            }
            Document::Diff { .. } => return,
            Document::File { .. } => {}
        }
        self.load(false, cx);
    }

    fn load(&mut self, is_new_file: bool, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let workdir: std::path::PathBuf = model.workdir.clone();
        let has_head: bool = model.has_head();
        let document: Document = self.document.clone();
        let change: Option<FileChange> = model.change_of(document.path()).cloned();
        let has_versions: bool = model.is_repository() && !document.is_outside();
        let known: Vec<Arc<Picture>> = self.pictures.iter().flat_map(Pictures::all).cloned().collect();
        let view: View = self.view;
        let is_file: bool = matches!(document, Document::File { .. });
        // a hidden editor still follows its file
        let has_body: bool = view != View::Preview || self.editor.is_some();
        let (committed, saves): (Option<Arc<Committed>>, usize) =
            self.editor.as_ref().map_or((None, 0), |editor| (editor.read(cx).committed(), editor.read(cx).saves()));
        let svg: gpui::SvgRenderer = cx.svg_renderer();
        let read: Task<Result<Content>> = cx.background_executor().spawn(async move {
            let body: Option<Body> = match (has_body, is_file) {
                (false, _) => None,
                (true, true) => {
                    let change: Option<&FileChange> = change.as_ref();
                    Some(read_file(&workdir, &document, has_head, has_versions.then_some((change, committed)))?)
                }
                (true, false) => Some(Body::Rows(memory::on_own_thread(|| read(&workdir, &document, has_head))?, None)),
            };
            let visual: Option<Result<Visual>> = (view != View::Editor).then(|| {
                if images::is_image(document.path()) {
                    return read_images(&workdir, &document, &known, &svg).map(Visual::Images);
                }
                read_pages(&workdir, &document).map(|sources| {
                    let twins: Option<Twins> = Twins::read(&sources);
                    Visual::Pages(sources, twins)
                })
            });
            Ok(Content { body, visual })
        });
        let window: AnyWindowHandle = self.window;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Content> = read.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| this.show(result, view, saves, is_new_file, window, cx))
            });
        }));
    }

    fn show(
        &mut self,
        result: Result<Content>,
        view: View,
        saves: usize,
        is_new_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old: Option<Pictures> = self.pictures.take();
        let mut old_pages: Option<Pages> = self.pages.take();
        self.drawn = view;
        give_back(self.loaded.take(), cx);
        self.shaper.clear();
        self.not_editable = None;
        self.error = None;
        self.visual_error = None;
        let visual: Option<Result<Visual>> = match result {
            Ok(Content { body, visual }) => {
                match body {
                    Some(Body::Editor(file, committed)) => self.show_editor(file, committed, saves, window, cx),
                    Some(Body::Rows(loaded, reason)) => {
                        self.loaded = Some(Arc::new(loaded));
                        self.not_editable = reason;
                        self.drop_missing_rows(cx);
                    }
                    None => {}
                }
                visual
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                None
            }
        };
        match visual {
            Some(Ok(Visual::Images(pictures))) => self.pictures = Some(pictures),
            Some(Ok(Visual::Pages(sources, twins))) => {
                // the text can be ahead of the disk
                let edited: Option<Source> =
                    self.editor.as_ref().and_then(|editor| Source::edited(editor.read(cx).text(cx)));
                let sources: [Option<Source>; 2] = edited.map_or(sources, |edited| [None, Some(edited)]);
                self.pages = Some(match old_pages.take() {
                    Some(mut pages) => {
                        pages.update(sources, twins, cx);
                        pages
                    }
                    None => {
                        let is_change: bool = matches!(self.document, Document::Diff { .. });
                        let path: String = self.document.path().to_owned();
                        Pages::new(self.model.clone(), path, sources, twins, is_change, cx)
                    }
                });
            }
            Some(Err(error)) => self.visual_error = Some(format!("{error:#}")),
            None => {}
        }
        if let Some(old) = old {
            image_view::release(&old, self.pictures.as_ref(), cx);
        }
        if let Some(old) = old_pages {
            old.release(cx);
        }
        self.find(false, cx);
        if let Some(line) = self.wanted.take() {
            self.go_to_line(line, window, cx);
        } else if is_new_file {
            self.block = 0;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.go_to_block(0, cx);
        }
        cx.notify();
    }

    fn show_editor(
        &mut self,
        file: TextFile,
        committed: Option<Arc<Committed>>,
        saves: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.editor {
            let is_taken: bool =
                editor.update(cx, |editor, cx| editor.follow_disk(file, committed, saves, window, cx));
            // saved meanwhile
            self.is_stale |= !is_taken && !self.is_visible;
            return;
        }
        let (model, path): (Entity<RepoModel>, String) = (self.model.clone(), self.document.path().to_owned());
        let editor: Entity<FileEditor> = cx.new(|cx| FileEditor::new(model, path, file, committed, window, cx));
        cx.subscribe(&editor, |this, _, event, cx| match event {
            FileEditorEvent::Edited => {
                this.draw_page_later(cx);
                this.show_found(cx);
            }
            FileEditorEvent::Scrolled => this.follow_editor(cx),
            FileEditorEvent::Arranged => cx.notify(),
            FileEditorEvent::Reload => this.load(false, cx),
        })
        .detach();
        self.editor = Some(editor);
    }

    fn draw_page_later(&mut self, cx: &mut Context<Self>) {
        if self.pages.is_none() { return; }
        self.page_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAGE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                let source: Option<Source> =
                    this.editor.as_ref().and_then(|editor| Source::edited(editor.read(cx).text(cx)));
                if let (Some(pages), Some(source)) = (&mut this.pages, source) {
                    pages.update([None, Some(source)], None, cx);
                    cx.notify();
                }
            });
        }));
    }

    /// Keeps the page at the place of the text beside it.
    fn follow_editor(&mut self, cx: &mut Context<Self>) {
        if self.drawn != View::Split { return; }
        if let (Some(pages), Some(editor)) = (&self.pages, &self.editor) {
            let offset: usize = editor.read(cx).top_offset(cx);
            pages.scroll_to_source(offset, cx);
        }
    }

    /// Pictures have nothing to search.
    fn has_text(&self) -> bool {
        self.view != View::Preview || !images::is_image(self.document.path())
    }

    /// Editor that is on screen.
    fn shown_editor(&self) -> Option<&Entity<FileEditor>> {
        self.editor.as_ref().filter(|_| self.drawn != View::Preview && self.loaded.is_none())
    }

    /// Opens the search. Returns false when there is no text on screen.
    pub fn search(&mut self, is_replacing: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.has_text() { return false; }
        let words: Option<String> = match self.shown_editor() {
            Some(editor) => editor.read(cx).selected_words(cx),
            None => self.pages.as_ref().and_then(|pages| pages.selected_words(cx)),
        };
        let words: Option<String> = words.filter(|words| words.len() <= MAX_WORDS && !words.contains('\n'));
        let search: &mut Search = self.search.get_or_insert_with(|| {
            let bar: Entity<SearchBar> = cx.new(|cx| SearchBar::new(window, cx));
            let events: Subscription = cx.subscribe_in(&bar, window, Self::on_search);
            Search { bar, is_open: true, rows: None, pages: Vec::new(), _events: events }
        });
        search.is_open = true;
        search.bar.clone().update(cx, |bar, cx| bar.focus(words, is_replacing, window, cx));
        self.find(true, cx);
        cx.notify();
        true
    }

    fn on_search(&mut self, _: &Entity<SearchBar>, event: &SearchEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SearchEvent::Changed => self.find(true, cx),
            SearchEvent::Step { is_back } => self.step(*is_back, cx),
            SearchEvent::Replace | SearchEvent::ReplaceAll => {
                let (Some(search), Some(editor)) = (&self.search, self.shown_editor().cloned()) else { return };
                let replacement: String = search.bar.read(cx).replacement(cx);
                if matches!(event, SearchEvent::Replace) {
                    editor.update(cx, |editor, cx| editor.replace(&replacement, window, cx));
                } else {
                    let count: usize = editor.update(cx, |editor, cx| editor.replace_all(&replacement, window, cx));
                    let message: String = if count == 1 { "1 match replaced".into() } else { format!("{count} matches replaced") };
                    self.model.update(cx, |model, cx| model.notice(message, false, cx));
                }
                self.show_found(cx);
            }
            SearchEvent::Closed => self.close_search(window, cx),
        }
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else { return };
        search.is_open = false;
        search.rows = None;
        search.pages.clear();
        let shown: Option<Entity<FileEditor>> = self.shown_editor().cloned();
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.close_search(shown.is_some(), cx));
        }
        if let Some(pages) = &mut self.pages {
            pages.close_search(cx);
        }
        match shown {
            Some(editor) => editor.update(cx, |editor, cx| editor.focus(window, cx)),
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    /// Looks again in what is on screen, from there when something else `is_new`.
    fn find(&mut self, is_new: bool, cx: &mut Context<Self>) {
        let shown: Option<Entity<FileEditor>> = self.shown_editor().cloned();
        let Some(search) = self.search.as_mut().filter(|search| search.is_open) else { return };
        let criteria: Criteria = search.bar.read(cx).criteria().clone();
        search.rows = search.rows.take().filter(|_| is_new);
        if self.drawn != View::Preview && let Some(loaded) = &self.loaded {
            let rows: &mut FoundRows = search.rows.get_or_insert_with(|| FoundRows::new(&loaded.diff));
            rows.find(&criteria);
            rows.start_at(rows_on_screen(&self.scroll).start);
            if is_new {
                self.show_found_row();
            }
        } else if let Some(editor) = shown {
            // the page beside it was searched when it was alone
            if let Some(pages) = &mut self.pages {
                pages.close_search(cx);
            }
            editor.update(cx, |editor, cx| {
                editor.search(&criteria, cx);
                if is_new {
                    editor.show_match(cx);
                }
            });
        } else if let Some(pages) = &mut self.pages {
            if !is_new || search.pages.is_empty() {
                search.pages = pages.observe(Self::follow_pages, cx);
            }
            pages.find(&criteria, is_new, cx);
        }
        self.show_found(cx);
    }

    fn follow_pages(&mut self, cx: &mut Context<Self>) {
        if self.drawn == View::Preview && self.pages.as_ref().is_some_and(|pages| pages.is_search_outdated(cx)) {
            self.find(false, cx);
        }
    }

    fn step(&mut self, is_back: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else { return };
        if !std::mem::replace(&mut search.is_open, true) {
            self.find(true, cx);
        } else if let Some(rows) = &mut search.rows {
            if is_back { rows.matcher.next_back() } else { rows.matcher.next() };
            self.show_found_row();
        } else if let Some(editor) = self.shown_editor() {
            editor.update(cx, |editor, cx| editor.step(is_back, cx));
        } else if let Some(pages) = &mut self.pages {
            pages.step(is_back, cx);
        }
        self.show_found(cx);
    }

    /// Tells the bar how the search went.
    fn show_found(&self, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_ref().filter(|search| search.is_open) else { return };
        let editor: Option<&Entity<FileEditor>> = self.shown_editor();
        let found: Found = match (&search.rows, editor) {
            (Some(rows), _) => Found::of(&rows.matcher),
            (None, Some(editor)) => Found::of(editor.read(cx).matcher(cx)),
            (None, None) => self.pages.as_ref().and_then(Pages::matcher).map(Found::of).unwrap_or_default(),
        };
        let can_replace: bool = editor.is_some();
        search.bar.update(cx, |bar, cx| bar.show(found, can_replace, cx));
        cx.notify();
    }

    /// Scrolls to the current match, if it is out of sight.
    fn show_found_row(&mut self) {
        let Some((row, _, place)) = self.search.as_ref().and_then(|search| search.rows.as_ref()?.current()) else { return };
        if !rows_on_screen(&self.scroll).contains(&row) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        let width: Pixels = self.scroll.0.borrow().base_handle.bounds().size.width;
        let is_diff: bool = matches!(self.document, Document::Diff { .. });
        let side: Pixels = if is_diff { width / 2. } else { width } - MATCH_ROOM;
        let left: Pixels = px(place as f32 * CHARACTER_WIDTH);
        if left < self.horizontal || left > self.horizontal + side {
            self.horizontal = (left - side / 2.).max(px(0.));
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &gpui::Keystroke = &event.keystroke;
        let is_searching: bool = self.search.as_ref().is_some_and(|search| search.is_open);
        match keystroke.key.as_str() {
            "escape" if is_searching => self.close_search(window, cx),
            "f3" if self.search.is_some() && self.has_text() => self.step(keystroke.modifiers.shift, cx),
            "r" if keystroke.modifiers.secondary(cx) && self.shown_editor().is_some() => drop(self.search(true, window, cx)),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A row found from elsewhere stands out until the next click.
    fn unselect(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
            cx.notify();
        }
    }

    pub fn is_loading(&self) -> bool {
        self.task_is_first() && self.error.is_none()
    }

    /// Nothing was read yet.
    fn task_is_first(&self) -> bool {
        self.loaded.is_none()
            && self.editor.is_none()
            && self.pictures.is_none()
            && self.pages.is_none()
            && self.visual_error.is_none()
    }

    /// Changed file whose rows can be picked for the next commit.
    fn divisible(&self) -> Option<(&FileChange, &Arc<Loaded>)> {
        let Document::Diff { source: DiffSource::Worktree, change } = &self.document else { return None };
        self.loaded.as_ref().filter(|loaded| loaded.diff.is_divisible).map(|loaded| (change, loaded))
    }

    /// Same as `divisible`, for what is on screen: the simple interface commits whole files.
    fn pickable(&self, cx: &App) -> Option<(&FileChange, &Arc<Loaded>)> {
        self.divisible().filter(|_| !is_simple(cx))
    }

    /// Rows edited since they were picked are not part of the commit anymore.
    fn drop_missing_rows(&mut self, cx: &mut Context<Self>) {
        let Some((change, loaded)) = self.divisible() else { return };
        let path: String = change.path.clone();
        let loaded: Arc<Loaded> = loaded.clone();
        self.model.update(cx, |model, cx| {
            let inclusion: &Inclusion = model.inclusion(&path);
            if !matches!(inclusion, Inclusion::Rows(_)) { return; }
            let valid: Inclusion = inclusion.with_rows(&loaded.keys, &[], true);
            if valid != *inclusion {
                model.include([path], &valid, cx);
            }
        });
    }

    fn include_rows(&mut self, rows: Range<usize>, is_included: bool, cx: &mut Context<Self>) {
        let Some((change, loaded)) = self.divisible() else { return };
        let path: String = change.path.clone();
        let keys: Vec<RowKey> =
            loaded.diff.rows.get(rows).unwrap_or_default().iter().filter_map(|row| row.key).collect();
        let loaded: Arc<Loaded> = loaded.clone();
        self.model.update(cx, |model, cx| {
            let inclusion: Inclusion = model.inclusion(&path).with_rows(&loaded.keys, &keys, is_included);
            model.include([path], &inclusion, cx);
        });
    }

    fn go_to_block(&mut self, block: usize, cx: &mut Context<Self>) {
        let Some(loaded) = &self.loaded else { return };
        let Some(rows) = loaded.diff.blocks.get(block) else { return };
        self.block = block;
        self.selected = None;
        self.scroll.scroll_to_item(rows.start, ScrollStrategy::Center);
        cx.notify();
    }

    /// Shows a line of the working tree, counted from zero, or the ones deleted before it.
    pub fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != View::Editor {
            self.set_view(View::Editor, cx);
            self.loaded = None;
        }
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.focus_line(line, window, cx));
            return;
        }
        let Some(loaded) = self.loaded.clone() else {
            self.wanted = Some(line);
            return;
        };
        let rows: &[DiffRow] = &loaded.diff.rows;
        let is_there = |row: &DiffRow| row.right.as_ref().is_some_and(|right| right.number as usize > line);
        let mut row: usize = rows.iter().position(is_there).unwrap_or(rows.len().saturating_sub(1));
        while row > 0 && rows.get(row).is_some_and(|row| row.kind == RowKind::Context) {
            if rows[row - 1].kind != RowKind::Removed { break; }
            row -= 1;
        }
        let distance = |block: &Range<usize>| if block.contains(&row) { 0 } else { block.start.abs_diff(row) };
        self.block = (0..loaded.diff.blocks.len()).min_by_key(|&block| distance(&loaded.diff.blocks[block])).unwrap_or(0);
        self.selected = Some(row);
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<LineRow> {
        let Some(loaded) = self.loaded.clone() else { return Vec::new() };
        let is_file: bool = matches!(self.document, Document::File { .. });
        let mut shaper: Shaper = std::mem::take(&mut self.shaper);
        shaper.keep_around(&range);
        let mut rows: Vec<LineRow> = Vec::with_capacity(range.len());
        for index in range {
            let Some(row) = loaded.diff.rows.get(index) else { break };
            let model: &RepoModel = self.model.read(cx);
            let inclusion: Option<&Inclusion> = self.pickable(cx).map(|(change, _)| model.inclusion(&change.path));
            let is_included: Option<bool> = inclusion.zip(row.key.as_ref()).map(|(inclusion, key)| inclusion.contains(key));
            let look: RowLook = if is_file { RowLook::File } else { RowLook::of(row.kind, is_included == Some(false)) };
            let halves = shaper.shape(index, &loaded.diff, &loaded.comments, look, window);
            let middle: Middle = match (is_file, inclusion, is_included) {
                (true, ..) => Middle::Nothing,
                (false, None, _) => Middle::Line,
                (false, Some(_), None) => Middle::Column(None),
                (false, Some(inclusion), Some(is_included)) => {
                    let block: Option<BlockBox> = loaded.block_at(index).map(|rows| loaded.block_box(rows, inclusion));
                    Middle::Column(Some(Boxes { is_included, block }))
                }
            };
            let found: Option<&FoundRows> = self.search.as_ref().and_then(|search| search.rows.as_ref());
            let marks: Vec<Mark> = found.map_or_else(Vec::new, |rows| rows.marks_of(index));
            let row: LineRow = LineRow::new(halves, look, middle, self.horizontal);
            rows.push(row.selected(self.selected == Some(index)).marked(marks));
        }
        self.shaper = shaper;
        rows
    }

    /// Row and box under the mouse.
    fn box_at(&self, position: Point<Pixels>) -> Option<(usize, BoxKind)> {
        let list: &gpui::ScrollHandle = &self.scroll.0.borrow().base_handle;
        let position: Point<Pixels> = position - list.bounds().origin;
        let top: Pixels = position.y - list.offset().y;
        if top < px(0.) { return None; }
        let index: usize = (top / LINE_HEIGHT) as usize;
        let kind: BoxKind = BoxKind::at(gpui::point(position.x, top - index as f32 * LINE_HEIGHT), list.bounds().size.width)?;
        Some((index, kind))
    }

    fn on_click(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        let ClickEvent::Mouse(click) = event else { return };
        let Some((index, kind)) = self.box_at(click.up.position) else { return };
        if self.box_at(click.down.position) != Some((index, kind)) { return; }
        let Some((change, loaded)) = self.pickable(cx) else { return };
        let Some(key) = loaded.diff.rows.get(index).and_then(|row| row.key) else { return };
        let inclusion: &Inclusion = self.model.read(cx).inclusion(&change.path);
        match kind {
            BoxKind::Block => {
                let Some(rows) = loaded.block_at(index) else { return };
                let is_all: bool = loaded.block_box(rows.clone(), inclusion).is_all;
                self.include_rows(rows, !is_all, cx);
            }
            BoxKind::Line => {
                let is_included: bool = inclusion.contains(&key);
                let anchor: usize = self.anchor.filter(|_| event.modifiers().shift).unwrap_or(index);
                self.anchor = Some(index);
                self.include_rows(anchor.min(index)..anchor.max(index) + 1, !is_included, cx);
            }
        }
    }

    /// End of the bar of tabs: how to see the document another way.
    pub fn render_views(&self, cx: &mut Context<Self>) -> Div {
        let model: &RepoModel = self.model.read(cx);
        let change: Option<FileChange> = match &self.document {
            Document::Diff { change, .. } => Some(change.clone()),
            Document::File { path } => model.change_of(path).cloned(),
        };
        let is_file: bool = matches!(self.document, Document::File { .. });
        let is_worktree: bool = matches!(&self.document, Document::Diff { source: DiffSource::Worktree, .. });
        let other: Option<(&str, &str, Document)> = match &change {
            Some(change) if is_file => {
                let diff: Document = Document::Diff { source: DiffSource::Worktree, change: change.clone() };
                Some(("diff-arrows", "Show diff", diff))
            }
            Some(change) if is_worktree && change.kind != ChangeKind::Deleted => {
                Some(("file-text", "Show file", Document::File { path: change.path.clone() }))
            }
            _ => None,
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .when_some(other, |bar, (glyph, tooltip, document)| {
                bar.child(icon_button("other-view", glyph, tooltip.to_owned(), true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let document: Document = document.clone();
                        this.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
                    },
                )))
            })
    }

    /// Choice of the view, over the corner of the content.
    fn render_selector(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.has_views() { return None; }
        // a diff already has two sides
        let is_file: bool = matches!(self.document, Document::File { .. });
        let bars: Pixels = match &self.editor {
            Some(editor) if self.drawn == View::Editor => editor.read(cx).bars_height(),
            None if self.drawn == View::Editor && self.not_editable.is_some() => TOOLBAR_HEIGHT,
            _ => px(0.),
        };
        let choices = View::CHOICES.into_iter().filter(|(view, _, _)| is_file || *view != View::Split);
        Some(
            div()
                .absolute()
                .top(px(6.) + bars)
                .right(px(14.))
                .flex()
                .p(px(2.))
                .gap(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(CONTROL_BORDER))
                .bg(rgb(RAISED))
                .shadow_md()
                .occlude()
                .children(choices.map(|(view, glyph, name)| {
                    let is_on: bool = self.view == view;
                    let tooltip: SharedString = name.into();
                    div()
                        .id(name)
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(30.))
                        .h(px(22.))
                        .rounded(px(5.))
                        .when(is_on, |choice| choice.bg(rgb(CONTROL_ACTIVE)))
                        .when(!is_on, |choice| choice.hover(|style| style.bg(rgb(CONTROL_HOVER))))
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                        .child(icon(glyph, px(16.), rgb(if is_on { TEXT } else { TEXT_DIM })))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_view(view, cx)))
                })),
        )
    }

    /// Bar of a diff, under the tabs.
    fn render_tools(&self, cx: &mut Context<Self>) -> Div {
        let blocks: usize = self.loaded.as_ref().map_or(0, |loaded| loaded.diff.blocks.len());
        let position: String = match blocks {
            0 => String::new(),
            1 => "1 change".to_owned(),
            _ => format!("Change {} of {blocks}", self.block + 1),
        };
        let model: &RepoModel = self.model.read(cx);
        let picked: Option<(usize, usize)> = self.pickable(cx).map(|(change, loaded)| {
            let inclusion: &Inclusion = model.inclusion(&change.path);
            let included: usize = match inclusion {
                Inclusion::None => 0,
                Inclusion::Rows(_) => loaded.keys.iter().filter(|key| inclusion.contains(key)).count(),
                Inclusion::All => loaded.keys.len(),
            };
            (included, loaded.keys.len())
        });
        toolbar()
            .overflow_hidden()
            .child(
                icon_button("previous-change", "arrow-up", "Previous change", self.block > 0).on_click(cx.listener(
                    |this, _, _, cx| {
                        if this.block > 0 {
                            this.go_to_block(this.block - 1, cx);
                        }
                    },
                )),
            )
            .child(
                icon_button("next-change", "arrow-down", "Next change", self.block + 1 < blocks)
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_block(this.block + 1, cx))),
            )
            .when_some(picked, |bar, (included, count)| {
                let is_all: bool = included == count;
                let label: String = match included {
                    0 => "Not in the commit".into(),
                    _ if is_all => "In the commit".into(),
                    _ => format!("{included} of {count} lines in the commit"),
                };
                bar.child(separator()).child(
                    div()
                        .id("pick-file")
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(CONTROL_HEIGHT)
                        .px(px(8.))
                        .gap(px(8.))
                        .rounded(CONTROL_RADIUS)
                        .hover(|style| style.bg(rgb(CONTROL_HOVER)))
                        .child(checkbox("pick-file-box", included > 0, !is_all))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let rows: usize = this.loaded.as_ref().map_or(0, |loaded| loaded.diff.rows.len());
                            this.include_rows(0..rows, !is_all, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .pr(if self.has_views() { SELECTOR_ROOM } else { px(8.) })
                    .text_color(rgb(TEXT_DIM))
                    .child(position),
            )
    }

    fn render_text(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let (Some(editor), None) = (&self.editor, &self.loaded) { return editor.clone().into_any_element(); }
        let reason: Option<Div> = self.not_editable.map(|reason| strip(reason.0).text_color(rgb(TEXT_DIM)));
        let count: usize = self.loaded.as_ref().map_or(0, |loaded| loaded.diff.rows.len());
        let notice: Option<String> = self.loaded.as_ref().and_then(|loaded| loaded.notice.clone());
        let tools: Option<Div> = matches!(self.document, Document::Diff { .. }).then(|| self.render_tools(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(tools)
            .children(reason.filter(|_| notice.is_none()))
            .child(
                div()
                    .id("diff-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .font_family(MONO_FONT)
                    .text_size(FONT_SIZE)
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| this.unselect(cx)))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| this.unselect(cx)))
                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| this.on_click(event, cx)))
                    .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                        let delta: gpui::Point<Pixels> = event.delta.pixel_delta(LINE_HEIGHT);
                        let amount: Pixels = if event.modifiers.shift && delta.x == px(0.) { delta.y } else { delta.x };
                        if amount != px(0.) {
                            let widest: usize = this.loaded.as_ref().map_or(0, |loaded| loaded.widest);
                            let limit: Pixels = px(widest.saturating_sub(20) as f32 * CHARACTER_WIDTH);
                            this.horizontal = (this.horizontal - amount).clamp(px(0.), limit);
                            cx.notify();
                        }
                    }))
                    .map(|body| match notice {
                        Some(notice) => body.child(empty_state(notice)),
                        None => body
                            .child(
                                uniform_list("diff-rows", count + END_GAP_ROWS, cx.processor(Self::render_rows))
                                    .size_full()
                                    .track_scroll(&self.scroll),
                            )
                            .child(Scrollbar::vertical(&self.scroll)),
                    }),
            )
            .into_any_element()
    }

    fn render_visual(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = &self.visual_error { return empty_state(error.clone()).into_any_element(); }
        if let Some(pictures) = &self.pictures { return pictures.render().into_any_element(); }
        let set_width = |this: &mut Self, width: Pixels| {
            if let Some(pages) = &mut this.pages {
                pages.set_width(width);
            }
        };
        div().size_full().children(self.pages.as_ref().map(|pages| pages.render(set_width, cx))).into_any_element()
    }
}

fn give_back(loaded: Option<Arc<Loaded>>, cx: &App) {
    let Some(loaded) = loaded else { return };
    let work = async move {
        drop(loaded);
        memory::give_back();
    };
    cx.background_executor().spawn(work).detach();
}

fn read_images(
    workdir: &Path,
    document: &Document,
    known: &[Arc<Picture>],
    svg: &gpui::SvgRenderer,
) -> Result<Pictures> {
    let (versions, is_change): ([Option<Version>; 2], bool) = match document {
        Document::Diff { source, change } => (contents::versions(workdir, source, change)?, true),
        Document::File { path } => {
            let version: Version = Version::on_disk(workdir, path).context("This file is not there anymore")?;
            ([None, Some(version)], false)
        }
    };
    Ok(Pictures::read(workdir, document.path(), versions, is_change, known, svg))
}

fn read_pages(workdir: &Path, document: &Document) -> Result<[Option<Source>; 2]> {
    let (versions, commits) = match document {
        Document::Diff { source, change } => {
            (contents::versions(workdir, source, change)?, contents::commits(workdir, source)?)
        }
        Document::File { path } => {
            let version: Version = Version::on_disk(workdir, path).context("This file is not there anymore")?;
            ([None, Some(version)], [None, None])
        }
    };
    let [before, after] = versions;
    let read = |version: Option<Version>, commit: Option<ObjectId>| {
        version.map(|version| Source::read(workdir, &version, commit)).transpose()
    };
    Ok([read(before, commits[0])?, read(after, commits[1])?])
}

/// Text of a file. `repository` is what it takes to compare it, missing in a plain folder.
fn read_file(
    workdir: &Path,
    document: &Document,
    has_head: bool,
    repository: Option<(Option<&FileChange>, Option<Arc<Committed>>)>,
) -> Result<Body> {
    let content: Vec<u8> = std::fs::read(workdir.join(document.path())).context("This file is not there anymore")?;
    let file: TextFile = match text::parse(&content) {
        Ok(file) => file,
        Err(reason) => return Ok(Body::Rows(memory::on_own_thread(|| read(workdir, document, has_head))?, Some(reason))),
    };
    let committed: Option<Arc<Committed>> = match repository {
        // the file can still be edited without its marks
        Some((change, known)) => Committed::read(workdir, document.path(), change, known).unwrap_or_default(),
        None => None,
    };
    Ok(Body::Editor(file, committed))
}

fn read(workdir: &Path, document: &Document, has_head: bool) -> Result<Loaded> {
    let diff: FileDiff = match document {
        Document::Diff { source, change } => diff::read(workdir, source, change, has_head)?,
        Document::File { path } => diff::read_file(workdir, path)?,
    };
    let comments: Comments = Comments::read(&diff, Syntax::of(document.path()));
    let widest: usize = diff
        .rows
        .iter()
        .flat_map(|row| row.left.iter().chain(&row.right))
        .map(|line| diff.text(line).chars().count())
        .max()
        .unwrap_or_default();
    let keys: Vec<RowKey> = diff.rows.iter().filter_map(|row| row.key).collect();
    let has_weight: bool = diff.notice.is_some_and(|notice| notice == diff::BINARY || notice == diff::TOO_LARGE);
    let weights: Option<String> = has_weight.then(|| weights(workdir, document).ok()).flatten();
    let notice: Option<String> = diff.notice.map(|notice| match weights {
        Some(weights) => format!("{notice}, {weights}"),
        None => notice.to_owned(),
    });
    Ok(Loaded { diff, keys, widest, comments, notice })
}

/// Size of a file, before and after a change if there is one.
fn weights(workdir: &Path, document: &Document) -> Result<String> {
    let versions: [Option<Version>; 2] = match document {
        Document::Diff { source, change } => contents::versions(workdir, source, change)?,
        Document::File { path } => [None, Version::on_disk(workdir, path)],
    };
    let weights: Vec<String> =
        versions.iter().flatten().map(|version| version.weight(workdir).map(weight)).collect::<Result<_>>()?;
    Ok(weights.join(" → "))
}

/// Whole rows on screen.
fn rows_on_screen(scroll: &UniformListScrollHandle) -> Range<usize> {
    let list: &gpui::ScrollHandle = &scroll.0.borrow().base_handle;
    let row_at = |height: Pixels| (height.max(px(0.)) / LINE_HEIGHT) as usize;
    let top: Pixels = -list.offset().y;
    row_at(top + LINE_HEIGHT - px(1.))..row_at(top + list.bounds().size.height)
}

impl Loaded {
    /// Block of several rows that starts at this one.
    fn block_at(&self, index: usize) -> Option<Range<usize>> {
        let position: usize = self.diff.blocks.binary_search_by_key(&index, |block| block.start).ok()?;
        Some(self.diff.blocks[position].clone()).filter(|block| block.len() > 1)
    }

    fn block_box(&self, rows: Range<usize>, inclusion: &Inclusion) -> BlockBox {
        let mut keys = self.diff.rows[rows].iter().filter_map(|row| row.key.as_ref());
        match inclusion {
            Inclusion::None => BlockBox { is_any: false, is_all: false },
            Inclusion::All => BlockBox { is_any: true, is_all: true },
            Inclusion::Rows(_) => {
                let is_all: bool = keys.clone().all(|key| inclusion.contains(key));
                BlockBox { is_any: keys.any(|key| inclusion.contains(key)), is_all }
            }
        }
    }
}

impl Focusable for DiffPanel {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar: Option<Entity<SearchBar>> =
            self.search.as_ref().filter(|search| search.is_open && self.has_text()).map(|search| search.bar.clone());
        let view: Div = div()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .children(bar);
        if let Some(error) = &self.error { return view.child(empty_state(error.clone())); }
        let content: AnyElement = match self.drawn {
            View::Editor => self.render_text(cx),
            View::Preview => self.render_visual(cx),
            View::Split => {
                let (text, visual): (AnyElement, AnyElement) = (self.render_text(cx), self.render_visual(cx));
                let side = || resizable_panel().size_range(MIN_SIDE_WIDTH..Pixels::MAX);
                h_resizable(("split", cx.entity_id()))
                    .child(side().child(text))
                    .child(side().child(visual))
                    .into_any_element()
            }
        };
        view.child(div().relative().flex_1().min_h_0().child(content).children(self.render_selector(cx)))
    }
}
