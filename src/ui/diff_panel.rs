use super::file_editor::{FileEditor, FileEditorEvent, strip};
use super::highlight::{Highlighter, Spans, Syntax};
use super::image_view::{self, Picture, Pictures};
use super::inclusion::Inclusion;
use super::layout::is_simple;
use super::markdown_view::{Pages, Source, is_markdown};
use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{checkbox, empty_state, icon, icon_button, separator, toolbar};
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    UniformListScrollHandle, Window, combine_highlights, div, prelude::FluentBuilder as _, px, rgb, rgba, uniform_list,
};
use gpui_component::resizable::{h_resizable, resizable_panel};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::filesystem::text::{self, NotEditable, TextFile};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::contents::{self, Version};
use mx_git_viewer::git::diff::{self, DiffRow, DiffSource, FileDiff, Line, RowKey, RowKind};
use mx_git_viewer::git::line_changes::Committed;
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::images;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub const LINE_HEIGHT: Pixels = px(20.);

/// Advance of a character of the mono font at the interface size.
const CHARACTER_WIDTH: f32 = 7.8;

/// Empty rows that let the last line leave the bottom of the panel.
pub const END_GAP_ROWS: usize = 5;

/// Kept free at the end of a bar, under the choice of the view.
const SELECTOR_ROOM: Pixels = px(96.);
const MIN_SIDE_WIDTH: Pixels = px(160.);
const SELECTED_ROW: u32 = 0x5b8ff94d;

/// Pause in the typing after which the page beside is drawn again.
const PAGE_DELAY: Duration = Duration::from_millis(150);

/// Ways to see a file that is more than its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Source,
    /// Text on the left, result on the right.
    Split,
    Rendered,
}

struct Loaded {
    diff: FileDiff,
    /// Changed rows, in order.
    keys: Vec<RowKey>,
    widest: usize,
    left: Vec<Spans>,
    right: Vec<Spans>,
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
    Pages([Option<Source>; 2]),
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
    pub fn new(model: Entity<RepoModel>, document: Document, window: &Window, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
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
            }),
        ];
        let view: View = match (&document, images::is_image(document.path())) {
            (_, true) => View::Rendered,
            (Document::File { path }, _) if is_markdown(path) => View::Rendered,
            // changes are easier to tell from the source
            _ => View::Source,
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
        self.is_visible = is_visible;
        if is_visible && self.is_stale {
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
            self.view = if images::is_image(self.document.path()) { View::Rendered } else { View::Source };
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
        let is_repository: bool = model.is_repository();
        let known: Vec<Arc<Picture>> = self.pictures.iter().flat_map(Pictures::all).cloned().collect();
        let view: View = self.view;
        let is_file: bool = matches!(document, Document::File { .. });
        // a hidden editor still follows its file
        let has_body: bool = view != View::Rendered || self.editor.is_some();
        let (committed, saves): (Option<Arc<Committed>>, usize) =
            self.editor.as_ref().map_or((None, 0), |editor| (editor.read(cx).committed(), editor.read(cx).saves()));
        let svg: gpui::SvgRenderer = cx.svg_renderer();
        let read: Task<Result<Content>> = cx.background_executor().spawn(async move {
            let body: Option<Body> = match (has_body, is_file) {
                (false, _) => None,
                (true, true) => {
                    let change: Option<&FileChange> = change.as_ref();
                    Some(read_file(&workdir, &document, has_head, is_repository.then_some((change, committed)))?)
                }
                (true, false) => Some(Body::Rows(read(&workdir, &document, has_head)?, None)),
            };
            let visual: Option<Result<Visual>> = (view != View::Source).then(|| {
                if images::is_image(document.path()) {
                    return read_images(&workdir, &document, &known, &svg).map(Visual::Images);
                }
                read_pages(&workdir, &document).map(Visual::Pages)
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
        self.loaded = None;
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
            Some(Ok(Visual::Pages(sources))) => {
                // the text can be ahead of the disk
                let edited: Option<Source> =
                    self.editor.as_ref().and_then(|editor| Source::edited(editor.read(cx).text(cx)));
                let sources: [Option<Source>; 2] = edited.map_or(sources, |edited| [None, Some(edited)]);
                self.pages = Some(match old_pages.take() {
                    Some(mut pages) => {
                        pages.update(sources, cx);
                        pages
                    }
                    None => {
                        let is_change: bool = matches!(self.document, Document::Diff { .. });
                        Pages::new(self.model.clone(), self.document.path().to_owned(), sources, is_change, cx)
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
            FileEditorEvent::Edited => this.draw_page_later(cx),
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
                    pages.update([None, Some(source)], cx);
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
        if self.view != View::Source {
            self.set_view(View::Source, cx);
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

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(loaded) = self.loaded.clone() else { return Vec::new() };
        let horizontal: Pixels = self.horizontal;
        let is_file: bool = matches!(self.document, Document::File { .. });
        let inclusion: Option<Inclusion> =
            self.pickable(cx).map(|(change, _)| self.model.read(cx).inclusion(&change.path).clone());
        range
            .filter_map(|index| Some((index, loaded.diff.rows.get(index)?)))
            .map(|(index, row)| {
                let mark: Option<Div> =
                    (self.selected == Some(index)).then(|| div().absolute().inset_0().bg(rgba(SELECTED_ROW)));
                let line: Div = div().relative().flex().w_full().h(LINE_HEIGHT);
                if is_file {
                    return line.child(half(row.right.as_ref(), &loaded.right[index], None, 0, horizontal)).into_any_element();
                }
                let is_one_sided: bool = matches!(row.kind, RowKind::Added | RowKind::Removed);
                let (background, word): (Option<u32>, u32) = match row.kind {
                    RowKind::Context => (None, 0),
                    RowKind::Changed => (Some(DIFF_CHANGED), DIFF_CHANGED_WORD),
                    RowKind::Added => (Some(DIFF_ADDED), DIFF_ADDED_WORD),
                    RowKind::Removed => (Some(DIFF_REMOVED), DIFF_REMOVED_WORD),
                };
                let is_left_out: bool = match (&inclusion, &row.key) {
                    (Some(inclusion), Some(key)) => !inclusion.contains(key),
                    _ => false,
                };
                let side = |line: &Option<Line>, spans: &Spans| {
                    let background: Option<u32> =
                        if line.is_none() && is_one_sided { Some(DIFF_EMPTY) } else { background };
                    half(line.as_ref(), spans, background, word, horizontal).when(is_left_out, |half| half.opacity(0.5))
                };
                line.child(side(&row.left, &loaded.left[index]))
                    .child(match &inclusion {
                        Some(inclusion) => self.render_picker(index, row, inclusion, &loaded, cx),
                        None => div().flex_none().w(px(1.)).h_full().bg(rgb(BORDER)).into_any_element(),
                    })
                    .child(side(&row.right, &loaded.right[index]))
                    .children(mark)
                    .into_any_element()
            })
            .collect()
    }

    /// Middle column: a box for the block on its first row, then a box per line.
    fn render_picker(
        &self,
        index: usize,
        row: &DiffRow,
        inclusion: &Inclusion,
        loaded: &Loaded,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column: Div = div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(46.))
            .h_full()
            .px(px(6.))
            .gap(px(5.))
            .border_x_1()
            .border_color(rgb(BORDER));
        let Some(key) = &row.key else { return column.into_any_element() };
        let is_included: bool = inclusion.contains(key);
        let blocks: &[Range<usize>] = &loaded.diff.blocks;
        let block: Option<Range<usize>> = blocks
            .binary_search_by_key(&index, |block| block.start)
            .ok()
            .map(|position| blocks[position].clone())
            .filter(|block| block.len() > 1);
        let block_box: AnyElement = match block {
            Some(block) => {
                let mut rows = loaded.diff.rows[block.clone()].iter().filter_map(|row| row.key.as_ref());
                let is_all: bool = rows.clone().all(|key| inclusion.contains(key));
                let is_any: bool = rows.any(|key| inclusion.contains(key));
                checkbox(("block", index), is_any, !is_all)
                    .on_click(cx.listener(move |this, _, _, cx| this.include_rows(block.clone(), !is_all, cx)))
                    .into_any_element()
            }
            None => div().flex_none().size(px(15.)).into_any_element(),
        };
        column
            .child(block_box)
            .child(checkbox(("line", index), is_included, false).size(px(13.)).on_click(cx.listener(
                move |this, event: &ClickEvent, _, cx| {
                    let anchor: usize = this.anchor.filter(|_| event.modifiers().shift).unwrap_or(index);
                    this.anchor = Some(index);
                    this.include_rows(anchor.min(index)..anchor.max(index) + 1, !is_included, cx);
                },
            )))
            .into_any_element()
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
        let (glyph, name): (&str, &str) = match is_markdown(self.document.path()) {
            true => ("book-open-text", "Page"),
            false => ("image", "Image"),
        };
        let choices: [(View, &str, &str); 3] =
            [(View::Source, "code-xml", "Code"), (View::Split, "columns-2", "Side by side"), (View::Rendered, glyph, name)];
        // a diff already has two sides
        let is_file: bool = matches!(self.document, Document::File { .. });
        let bars: Pixels = match &self.editor {
            Some(editor) if self.drawn == View::Source => editor.read(cx).bars_height(),
            None if self.drawn == View::Source && self.not_editable.is_some() => TOOLBAR_HEIGHT,
            _ => px(0.),
        };
        let choices = choices.into_iter().filter(|(view, _, _)| is_file || *view != View::Split);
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
                        .when(is_on, |choice| choice.bg(rgb(SELECTION)))
                        .when(!is_on, |choice| choice.hover(|style| style.bg(rgb(CONTROL_HOVER))))
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                        .child(icon(glyph, px(15.), rgb(if is_on { TEXT } else { TEXT_DIM })))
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
            (loaded.keys.iter().filter(|key| inclusion.contains(key)).count(), loaded.keys.len())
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
        let notice: Option<&'static str> = self.loaded.as_ref().and_then(|loaded| loaded.diff.notice);
        let tools: Option<Div> = matches!(self.document, Document::Diff { .. }).then(|| self.render_tools(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(tools)
            .children(reason.filter(|_| notice.is_none()))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .font_family(MONO_FONT)
                    .text_size(FONT_SIZE)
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
        Err(reason) => return Ok(Body::Rows(read(workdir, document, has_head)?, Some(reason))),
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
    let syntax: Syntax = Syntax::of(document.path());
    let side = |line: fn(&DiffRow) -> Option<&Line>| -> Vec<Spans> {
        let mut highlighter: Highlighter = Highlighter::new(syntax);
        diff.rows.iter().map(|row| line(row).map_or_else(Vec::new, |line| highlighter.line(&line.text))).collect()
    };
    let left: Vec<Spans> = side(|row| row.left.as_ref());
    let right: Vec<Spans> = side(|row| row.right.as_ref());
    let widest: usize = diff
        .rows
        .iter()
        .flat_map(|row| row.left.iter().chain(&row.right))
        .map(|line| line.text.chars().count())
        .max()
        .unwrap_or_default();
    let keys: Vec<RowKey> = diff.rows.iter().filter_map(|row| row.key).collect();
    Ok(Loaded { diff, keys, widest, left, right })
}

fn half(line: Option<&Line>, spans: &Spans, background: Option<u32>, word: u32, horizontal: Pixels) -> Div {
    let number: String = line.map(|line| line.number.to_string()).unwrap_or_default();
    let text: Option<StyledText> = line.map(|line| {
        let emphasis = line.emphasis.clone().map(|range| {
            (range, HighlightStyle { background_color: Some(rgb(word).into()), ..HighlightStyle::default() })
        });
        StyledText::new(line.text.clone()).with_highlights(combine_highlights(spans.iter().cloned(), emphasis))
    });
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .when_some(background, |half, color| half.bg(rgb(color)))
        .child(
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(48.))
                .pr(px(10.))
                .text_color(rgb(0x5a5d63))
                .child(number),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(div().ml(-horizontal).whitespace_nowrap().line_height(LINE_HEIGHT).children(text)),
        )
}

impl Focusable for DiffPanel {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view: Div = div().relative().size_full().track_focus(&self.focus);
        if let Some(error) = &self.error { return view.child(empty_state(error.clone())); }
        let content: AnyElement = match self.drawn {
            View::Source => self.render_text(cx),
            View::Rendered => self.render_visual(cx),
            View::Split => {
                let (text, visual): (AnyElement, AnyElement) = (self.render_text(cx), self.render_visual(cx));
                let side = || resizable_panel().size_range(MIN_SIDE_WIDTH..Pixels::MAX);
                h_resizable(("split", cx.entity_id()))
                    .child(side().child(text))
                    .child(side().child(visual))
                    .into_any_element()
            }
        };
        view.child(content).children(self.render_selector(cx))
    }
}
