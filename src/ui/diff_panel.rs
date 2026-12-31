//! Tab of the viewer: finds out how to show a document, as a text, a diff, a merge, a page or a picture.

use super::diff_view::{DiffView, DiffViewEvent, Versions};
use super::file_editor::{FileEditor, FileEditorEvent, Role};
use super::image_view::{self, Picture, Pictures};
use super::layout::{SharedLayout, appearance, is_simple};
use super::markdown_view::{Page, Pages, Source, Twins, is_markdown};
use super::merge_view::{MergeView, MergeViewEvent, view_buttons};
use super::model::{Document, ModelEvent, RepoModel, native_path};
use super::motion::Glide;
use super::search_bar::Searchable as _;
use super::theme::*;
use super::widgets::{banner, empty_state, icon, icon_button, text_link, toggle_button, weight};
use crate::memory;
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::resizable::{h_resizable, resizable_panel};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::filesystem::text::{self, TextFile};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::contents::{self, Version};
use mx_git_viewer::git::diff::{self, DiffSource};
use mx_git_viewer::git::files;
use mx_git_viewer::git::line_changes::Committed;
use mx_git_viewer::git::merge::{self, Merge, Reading};
use mx_git_viewer::git::status::{ChangeKind, FileChange, Operation};
use mx_git_viewer::git::submodules::SubmoduleChange;
use mx_git_viewer::images;
use mx_git_viewer::language::{later, tr, tr_error};
use mx_git_viewer::logs;
use mx_git_viewer::settings::ConflictView;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
        (Self::Editor, "view-editor", later("Editor")),
        (Self::Split, "view-split", later("Editor and preview")),
        (Self::Preview, "view-preview", later("Preview")),
    ];
}

/// Text of a document.
enum Body {
    /// A file, with its committed version.
    File(TextFile, Role, Option<Arc<Committed>>),
    Diff(Box<Versions>),
    Merge(Box<Merge>, TextFile),
    /// Said in place of the text.
    Notice(String),
}

/// Text of a document on screen.
enum Sheet {
    File(Entity<FileEditor>),
    Diff(Entity<DiffView>),
    Merge(Entity<MergeView>),
    Notice(String),
}

/// Why a file in conflict is not shown as a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unmerged {
    /// The settings ask for the markers.
    Markers,
    Deleted { by_yours: bool },
    NotText,
}

/// Text that has a search of its own.
enum Section {
    Text(Entity<FileEditor>),
    Page(Entity<Page>),
}

impl Section {
    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        match self {
            Self::Text(text) => text.read(cx).has_focus(window, cx),
            Self::Page(page) => page.read(cx).has_focus(window, cx),
        }
    }

    fn open_search(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Text(text) => text.update(cx, |text, cx| text.open_search(false, window, cx)),
            Self::Page(page) => page.update(cx, |page, cx| page.open_search(false, window, cx)),
        }
    }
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
    is_ignored: bool,
    unmerged: Option<Unmerged>,
}

/// Tab of the viewer: a side-by-side diff, or a file of the working tree.
pub struct DiffPanel {
    model: Entity<RepoModel>,
    pub document: Document,
    /// Kept in every view, with its edits.
    sheet: Option<Sheet>,
    pictures: Option<Pictures>,
    pages: Option<Pages>,
    visual_error: Option<String>,
    view: View,
    /// View that the content was read for.
    drawn: View,
    /// Mark of the view in the selector.
    choice: Glide,
    error: Option<String>,
    unmerged: Option<Unmerged>,
    /// How files in conflict were shown last.
    conflicts: ConflictView,
    /// Line of the working tree to go to, once the content is read.
    wanted: Option<usize>,
    /// Its blame shows, once the content is read.
    wants_blame: bool,
    focus: FocusHandle,
    /// Editors are made once their file is read, away from any window.
    window: AnyWindowHandle,
    task: Option<Task<()>>,
    page_task: Option<Task<()>>,
    is_visible: bool,
    /// Left out of Git by its `.gitignore`.
    pub is_ignored: bool,
    /// The working tree changed while the tab was hidden.
    is_stale: bool,
    _subscriptions: Vec<Subscription>,
}

impl DiffPanel {
    pub fn new(model: Entity<RepoModel>, document: Document, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus: FocusHandle = cx.focus_handle();
        let subscriptions: Vec<Subscription> = vec![
            cx.on_focus(&focus, window, |this, window, cx| this.focus_diff(window, cx)),
            // nothing watches the folders outside of the repository
            cx.observe_window_activation(window, |this, window, cx| {
                if this.document.is_outside() && window.is_window_active() {
                    this.follow_worktree(cx);
                }
            }),
            cx.subscribe(&model, |this, _, event, cx| match event {
                ModelEvent::StatusChanged => this.follow_worktree(cx),
                ModelEvent::LogChanged if this.is_visible => this.follow_blame(cx),
                _ => {}
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.observe_global::<SharedLayout>(Self::follow_settings),
            cx.on_release(|this, cx| {
                if let Some(pictures) = this.pictures.take() {
                    image_view::release(&pictures, None, cx);
                }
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
            sheet: None,
            pictures: None,
            pages: None,
            visual_error: None,
            view,
            drawn: view,
            choice: Glide::default(),
            error: None,
            unmerged: None,
            conflicts: appearance(cx).conflicts,
            wanted: None,
            wants_blame: false,
            focus,
            window: window.window_handle(),
            task: None,
            page_task: None,
            is_visible: true,
            is_ignored: false,
            is_stale: false,
            _subscriptions: subscriptions,
        };
        panel.load(cx);
        panel
    }

    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let conflicts: ConflictView = appearance(cx).conflicts;
        if std::mem::replace(&mut self.conflicts, conflicts) == conflicts { return; }
        let is_conflicted: bool = matches!(&self.document, Document::Diff { change, .. } if change.kind == ChangeKind::Conflicted);
        // the other view starts from the disk
        if is_conflicted && self.save_now(cx) {
            self.follow_worktree(cx);
        }
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        let was_visible: bool = std::mem::replace(&mut self.is_visible, is_visible);
        if is_visible && (self.is_stale || !was_visible && self.document.is_outside()) {
            self.follow_worktree(cx);
        }
        if let Some(editor) = self.editor(cx).filter(|_| !is_visible) {
            editor.update(cx, |editor, cx| editor.save(cx));
        }
        if is_visible && !was_visible {
            self.follow_blame(cx);
        }
    }

    fn follow_blame(&self, cx: &mut Context<Self>) {
        match &self.sheet {
            Some(Sheet::File(editor)) => editor.update(cx, |editor, cx| editor.follow_blame(cx)),
            Some(Sheet::Diff(diff)) => diff.update(cx, |diff, cx| diff.follow_blame(cx)),
            _ => {}
        }
    }

    /// Shows who wrote each line, beside the text.
    pub fn show_blame(&mut self, cx: &mut Context<Self>) {
        if self.view == View::Preview {
            self.set_view(View::Editor, cx);
        }
        let Some(Sheet::File(editor)) = &self.sheet else {
            self.wants_blame = true;
            return;
        };
        match editor.read(cx).blame_refusal() {
            Some(refusal) => self.model.update(cx, |model, cx| model.notice(refusal, false, cx)),
            None => editor.update(cx, |editor, cx| editor.set_blamed(true, cx)),
        }
    }

    pub fn is_blaming(&self, cx: &App) -> bool {
        match &self.sheet {
            Some(Sheet::File(editor)) => editor.read(cx).is_blaming(cx),
            Some(Sheet::Diff(diff)) => diff.read(cx).is_blaming(cx),
            _ => false,
        }
    }

    /// Saves the edits of a tab about to be closed. Returns whether nothing would be lost.
    pub fn save_now(&self, cx: &mut App) -> bool {
        self.editor(cx).is_none_or(|editor| editor.update(cx, |editor, cx| editor.save_now(cx)))
    }

    /// Goes on with a file that has another path.
    pub fn follow_file(&mut self, path: String, cx: &mut Context<Self>) {
        match &mut self.document {
            Document::File { path: old } => *old = path.clone(),
            Document::Diff { source: DiffSource::Worktree, change } => change.path = path.clone(),
            // history keeps the names it had
            Document::Diff { .. } => return,
        }
        match &self.sheet {
            Some(Sheet::File(editor)) => editor.update(cx, |editor, cx| editor.set_path(path, cx)),
            Some(Sheet::Diff(diff)) => diff.update(cx, |diff, cx| diff.set_path(path, cx)),
            Some(Sheet::Merge(merge)) => merge.update(cx, |merge, cx| merge.set_path(path, cx)),
            _ => {}
        }
        if !self.has_views() {
            self.view = if images::is_image(self.document.path()) { View::Preview } else { View::Editor };
        }
        self.follow_worktree(cx);
    }

    /// What is selected in the text that has the cursor.
    pub fn selected_words(&self, cx: &App) -> Option<String> {
        self.editor(cx)?.read(cx).selected_words(cx)
    }

    /// Editor of the file, when there is one.
    fn editor(&self, cx: &App) -> Option<Entity<FileEditor>> {
        match self.sheet.as_ref()? {
            Sheet::File(editor) => Some(editor.clone()),
            Sheet::Diff(diff) => diff.read(cx).editor(1).cloned(),
            Sheet::Merge(merge) => Some(merge.read(cx).result().clone()),
            Sheet::Notice(_) => None,
        }
    }

    fn has_views(&self) -> bool {
        !matches!(self.sheet, Some(Sheet::Merge(_)))
            && (is_markdown(self.document.path()) || images::is_vector(self.document.path()))
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view == view { return; }
        logs::action(format_args!("View {view:?} of {}", self.document));
        self.view = view;
        self.load(cx);
        cx.notify();
    }

    fn follow_worktree(&mut self, cx: &mut Context<Self>) {
        self.is_stale = !self.is_visible;
        if self.is_stale { return; }
        match &mut self.document {
            Document::Diff { source: DiffSource::Worktree, change } => {
                *change = self.model.read(cx).change_of(&change.path).cloned().unwrap_or_else(|| {
                    // committed or rolled back
                    let submodule: Option<SubmoduleChange> =
                        change.submodule.map(|_| SubmoduleChange { is_moved: false, is_dirty: false });
                    FileChange { submodule, ..FileChange::new(change.path.clone(), ChangeKind::Modified) }
                });
            }
            Document::Diff { .. } => return,
            Document::File { .. } => {}
        }
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let workdir: std::path::PathBuf = model.workdir.clone();
        let has_head: bool = model.has_head();
        let (operation, conflicts): (Option<Operation>, ConflictView) = (model.status.operation, self.conflicts);
        let document: Document = self.document.clone();
        let change: Option<FileChange> = model.change_of(document.path()).cloned();
        let has_versions: bool = model.is_repository() && !document.is_outside();
        let known: Vec<Arc<Picture>> = self.pictures.iter().flat_map(Pictures::all).cloned().collect();
        let view: View = self.view;
        // a hidden editor still follows its file
        let has_body: bool = view != View::Preview || self.sheet.is_some();
        let (committed, saves): (Option<Arc<Committed>>, usize) =
            self.editor(cx).map_or((None, 0), |editor| (editor.read(cx).committed(), editor.read(cx).saves()));
        let svg: gpui::SvgRenderer = cx.svg_renderer();
        let read: Task<Result<Content>> = cx.background_executor().spawn(async move {
            let mut unmerged: Option<Unmerged> = None;
            let body: Option<Body> = match &document {
                _ if !has_body => None,
                Document::File { path } => {
                    Some(read_file(&workdir, path, has_versions.then_some((change.as_ref(), committed)))?)
                }
                Document::Diff { source: DiffSource::Worktree, change }
                    if change.kind == ChangeKind::Conflicted
                        && let Some((merge, file)) = read_merge(&workdir, change, operation, conflicts, &mut unmerged)? =>
                {
                    Some(Body::Merge(merge, file))
                }
                Document::Diff { source, change } => {
                    let versions = memory::on_own_thread(|| Versions::read(&workdir, source, change, has_head))?;
                    Some(match versions {
                        Ok(versions) => Body::Diff(Box::new(versions)),
                        Err(notice) => Body::Notice(with_weights(notice, &workdir, &document)),
                    })
                }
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
            let is_known: bool = change.is_some() || matches!(&body, Some(Body::File(_, _, Some(_))));
            let is_ignored: bool = matches!(document, Document::File { .. })
                && has_versions
                && !is_known
                && files::is_ignored(&workdir, document.path());
            Ok(Content { body, visual, is_ignored, unmerged })
        });
        let window: AnyWindowHandle = self.window;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Content> = read.await;
            let _ = window
                .update(cx, |_, window, cx| this.update(cx, |this, cx| this.show(result, view, saves, window, cx)));
        }));
    }

    fn show(&mut self, result: Result<Content>, view: View, saves: usize, window: &mut Window, cx: &mut Context<Self>) {
        let old: Option<Pictures> = self.pictures.take();
        let old_pages: Option<Pages> = self.pages.take();
        self.drawn = view;
        self.error = None;
        self.visual_error = None;
        let visual: Option<Result<Visual>> = match result {
            Ok(Content { body, visual, is_ignored, unmerged }) => {
                self.is_ignored = is_ignored;
                self.unmerged = unmerged;
                match body {
                    Some(Body::File(file, role, committed)) => self.show_file(file, role, committed, saves, window, cx),
                    Some(Body::Diff(versions)) => self.show_diff(*versions, saves, window, cx),
                    Some(Body::Merge(merge, file)) => self.show_merge(*merge, file, saves, window, cx),
                    Some(Body::Notice(notice)) => self.sheet = Some(Sheet::Notice(notice)),
                    None => {}
                }
                visual
            }
            Err(error) => {
                self.error = Some(tr_error(&format!("{error:#}")));
                None
            }
        };
        match visual {
            Some(Ok(Visual::Images(pictures))) => self.pictures = Some(pictures),
            Some(Ok(Visual::Pages(sources, twins))) => {
                let is_change: bool = matches!(self.document, Document::Diff { .. });
                // the text can be ahead of the disk
                let edited: Option<Source> =
                    self.editor(cx).filter(|_| !is_change).and_then(|editor| Source::edited(editor.read(cx).text(cx)));
                let sources: [Option<Source>; 2] = edited.map_or(sources, |edited| [None, Some(edited)]);
                self.pages = Some(match old_pages {
                    Some(mut pages) => {
                        pages.update(sources, twins, cx);
                        pages
                    }
                    None => {
                        let path: String = self.document.path().to_owned();
                        Pages::new(self.model.clone(), path, sources, twins, is_change, cx)
                    }
                });
            }
            Some(Err(error)) => self.visual_error = Some(tr_error(&format!("{error:#}"))),
            None => {}
        }
        if let Some(old) = old {
            image_view::release(&old, self.pictures.as_ref(), cx);
        }
        if let Some(line) = self.wanted.take() {
            self.go_to_line(line, window, cx);
        }
        cx.notify();
    }

    fn show_file(
        &mut self,
        file: TextFile,
        role: Role,
        committed: Option<Arc<Committed>>,
        saves: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Sheet::File(editor)) = self.sheet.as_ref()
            && editor.read(cx).role() == role
        {
            let is_taken: bool =
                editor.update(cx, |editor, cx| editor.follow_disk(file, committed, saves, window, cx));
            // saved meanwhile
            self.is_stale |= !is_taken && !self.is_visible;
            return;
        }
        let (model, path): (Entity<RepoModel>, String) = (self.model.clone(), self.document.path().to_owned());
        let editor: Entity<FileEditor> = cx.new(|cx| FileEditor::new(model, path, file, committed, role, window, cx));
        cx.subscribe(&editor, |this, _, event, cx| match event {
            FileEditorEvent::Edited => this.draw_page_later(cx),
            FileEditorEvent::Scrolled => this.follow_editor(cx),
            FileEditorEvent::Arranged | FileEditorEvent::Blame(_) => cx.notify(),
            FileEditorEvent::Reload => this.load(cx),
        })
        .detach();
        self.sheet = Some(Sheet::File(editor));
        if std::mem::take(&mut self.wants_blame) {
            self.show_blame(cx);
        }
    }

    fn show_diff(&mut self, versions: Versions, saves: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Document::Diff { source, change } = self.document.clone() else { return };
        if let Some(Sheet::Diff(diff)) = &self.sheet {
            let is_taken: bool = diff.update(cx, |diff, cx| diff.follow(change, versions, saves, window, cx));
            self.is_stale |= !is_taken && !self.is_visible;
            return;
        }
        let model: Entity<RepoModel> = self.model.clone();
        let diff: Entity<DiffView> = cx.new(|cx| DiffView::new(model, source, change, versions, window, cx));
        cx.subscribe(&diff, |this, _, event, cx| match event {
            DiffViewEvent::Reload => this.load(cx),
            DiffViewEvent::Blame => cx.notify(),
        })
        .detach();
        self.sheet = Some(Sheet::Diff(diff));
        if self.focus.is_focused(window) {
            self.focus_diff(window, cx);
        }
    }

    fn show_merge(&mut self, merge: Merge, file: TextFile, saves: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Sheet::Merge(view)) = &self.sheet
            && view.read(cx).is_same(&merge)
        {
            let is_taken: bool = view.update(cx, |view, cx| view.follow(file, saves, window, cx));
            self.is_stale |= !is_taken && !self.is_visible;
            return;
        }
        let (model, path): (Entity<RepoModel>, String) = (self.model.clone(), self.document.path().to_owned());
        let view: Entity<MergeView> = cx.new(|cx| MergeView::new(model, path, merge, file, window, cx));
        cx.subscribe(&view, |this, _, event, cx| match event {
            MergeViewEvent::Reload => this.load(cx),
        })
        .detach();
        self.sheet = Some(Sheet::Merge(view));
        if self.focus.is_focused(window) {
            self.focus_diff(window, cx);
        }
    }

    /// The focus of the panel belongs to the cursor of its diff, once there is one.
    fn focus_diff(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sheet.as_ref().filter(|_| self.drawn != View::Preview) {
            Some(Sheet::Diff(diff)) => diff.update(cx, |diff, cx| diff.focus(window, cx)),
            Some(Sheet::Merge(merge)) => merge.update(cx, |merge, cx| merge.focus(window, cx)),
            _ => {}
        }
    }

    fn draw_page_later(&mut self, cx: &mut Context<Self>) {
        if self.pages.is_none() { return; }
        self.page_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAGE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                let source: Option<Source> =
                    this.editor(cx).and_then(|editor| Source::edited(editor.read(cx).text(cx)));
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
        if let (Some(pages), Some(editor)) = (&self.pages, self.editor(cx)) {
            let offset: usize = editor.read(cx).top_offset(cx);
            pages.scroll_to_source(offset, cx);
        }
    }

    /// Texts on screen, the ones to search first when none has the focus.
    fn sections(&self, cx: &App) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        if self.drawn != View::Preview {
            match &self.sheet {
                Some(Sheet::File(editor)) => sections.push(Section::Text(editor.clone())),
                Some(Sheet::Diff(diff)) => {
                    let sides = [1, 0].into_iter().filter_map(|side| diff.read(cx).editor(side).cloned());
                    sections.extend(sides.map(Section::Text));
                }
                Some(Sheet::Merge(merge)) => {
                    sections.extend([1, 0, 2].map(|pane| Section::Text(merge.read(cx).editor(pane).clone())));
                }
                _ => {}
            }
        }
        if let Some(pages) = self.pages.as_ref().filter(|_| self.drawn != View::Editor) {
            sections.extend([1, 0].into_iter().filter_map(|side| pages.side(side).cloned()).map(Section::Page));
        }
        sections
    }

    /// Opens the search of the section that has the focus. Returns false when there is no text on screen.
    pub fn search(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let sections: Vec<Section> = self.sections(cx);
        let focused: Option<&Section> = sections.iter().find(|section| section.has_focus(window, cx));
        let Some(section) = focused.or(sections.first()) else { return false };
        section.open_search(window, cx);
        true
    }

    pub fn is_loading(&self) -> bool {
        self.task_is_first() && self.error.is_none()
    }

    /// Nothing was read yet.
    fn task_is_first(&self) -> bool {
        self.sheet.is_none()
            && self.pictures.is_none()
            && self.pages.is_none()
            && self.visual_error.is_none()
    }

    /// Shows a line of the working tree, counted from zero, or the ones deleted before it.
    pub fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != View::Editor {
            self.set_view(View::Editor, cx);
            self.wanted = Some(line);
            return;
        }
        match &self.sheet {
            Some(Sheet::File(editor)) => editor.update(cx, |editor, cx| editor.focus_line(line, window, cx)),
            Some(Sheet::Diff(diff)) => diff.update(cx, |diff, cx| diff.go_to_line(line, window, cx)),
            Some(Sheet::Merge(merge)) => {
                merge.read(cx).result().clone().update(cx, |editor, cx| editor.focus_line(line, window, cx));
            }
            Some(Sheet::Notice(_)) => {}
            None => self.wanted = Some(line),
        }
    }

    /// Whether the blame is on screen, and why it cannot be. None when what is on screen has no place for it.
    pub fn blame(&self, cx: &App) -> Option<(bool, Option<&'static str>)> {
        let is_submodule: bool = matches!(&self.document, Document::Diff { change, .. } if change.submodule.is_some());
        if is_submodule || self.drawn == View::Preview || !self.model.read(cx).is_repository() || self.document.is_outside() { return None; }
        let blamed: (bool, Option<&'static str>) = match &self.sheet {
            Some(Sheet::File(editor)) => (editor.read(cx).is_blamed(), editor.read(cx).blame_refusal()),
            Some(Sheet::Diff(diff)) => (diff.read(cx).is_blamed(), diff.read(cx).blame_refusal()),
            _ => return None,
        };
        // an option already on stays there to be turned off
        Some(blamed).filter(|(is_on, _)| *is_on || !is_simple(cx))
    }

    pub fn set_blamed(&self, is_blamed: bool, cx: &mut Context<Self>) {
        match &self.sheet {
            Some(Sheet::File(editor)) => editor.update(cx, |editor, cx| editor.set_blamed(is_blamed, cx)),
            Some(Sheet::Diff(diff)) => diff.update(cx, |diff, cx| diff.set_blamed(is_blamed, cx)),
            _ => {}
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
                Some(("diff-arrows", tr("Show diff"), diff))
            }
            Some(change) if is_worktree && change.kind != ChangeKind::Deleted && change.submodule.is_none() => {
                Some(("file-text", tr("Show file"), Document::File { path: change.path.clone() }))
            }
            _ => None,
        };
        let blame: Option<Stateful<Div>> = self.blame(cx).map(|(is_on, refusal)| match refusal {
            Some(refusal) => icon_button("blame", "user-round-pen", refusal, false),
            None => toggle_button("blame", "user-round-pen", if is_on { tr("Hide blame") } else { tr("Show blame") }, is_on)
                .on_click(cx.listener(move |this, _, _, cx| this.set_blamed(!is_on, cx))),
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .children(blame)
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
    fn render_selector(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.has_views() { return None; }
        // a diff already has two sides
        let is_file: bool = matches!(self.document, Document::File { .. });
        // under the bars of a file. The ones of a diff leave some room
        let bars: Pixels = match (&self.sheet, &self.pages) {
            _ if !is_file => px(0.),
            (Some(Sheet::File(editor)), _) if self.drawn == View::Editor => editor.read(cx).bars_height(cx),
            (_, Some(pages)) if self.drawn != View::Editor => {
                pages.side(1).map_or(px(0.), |page| page.read(cx).bars_height(cx))
            }
            _ => px(0.),
        };
        const WIDTH: Pixels = px(30.);
        const HEIGHT: Pixels = px(22.);
        const SPACE: Pixels = px(2.);
        let choices: Vec<(View, &str, &str)> =
            View::CHOICES.into_iter().filter(|(view, _, _)| is_file || *view != View::Split).collect();
        let chosen: usize = choices.iter().position(|(view, _, _)| *view == self.view).unwrap_or_default();
        let place: f32 = self.choice.toward(chosen as f32, window, cx);
        Some(
            div()
                .absolute()
                .top(px(6.) + bars)
                .right(px(14.))
                .flex()
                .p(SPACE)
                .gap(SPACE)
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(CONTROL_BORDER))
                .bg(rgb(RAISED))
                .shadow_md()
                .occlude()
                .child(
                    div()
                        .absolute()
                        .top(SPACE)
                        .left(SPACE + (WIDTH + SPACE) * place)
                        .w(WIDTH)
                        .h(HEIGHT)
                        .rounded(px(5.))
                        .bg(rgb(CONTROL_ACTIVE)),
                )
                .children(choices.into_iter().map(|(view, glyph, name)| {
                    let is_on: bool = self.view == view;
                    let tooltip: SharedString = name.into();
                    div()
                        .id(name)
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(WIDTH)
                        .h(HEIGHT)
                        .rounded(px(5.))
                        .when(!is_on, |choice| choice.hover(|style| style.bg(rgb(CONTROL_HOVER))))
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                        .child(icon(glyph, px(16.), rgb(if is_on { TEXT } else { TEXT_DIM })))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_view(view, cx)))
                })),
        )
    }

    fn render_text(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.sheet {
            Some(Sheet::File(editor)) => editor.clone().into_any_element(),
            Some(Sheet::Diff(diff)) => {
                let has_selector: bool = self.has_views();
                diff.update(cx, |diff, _| diff.has_selector = has_selector);
                diff.clone().into_any_element()
            }
            Some(Sheet::Merge(merge)) => merge.clone().into_any_element(),
            Some(Sheet::Notice(notice)) => empty_state(notice.clone()).into_any_element(),
            None => div().size_full().into_any_element(),
        }
    }

    fn render_banner(&self, cx: &App) -> Option<Div> {
        if self.document.is_outside() {
            let text: &str = match self.model.read(cx).is_repository() {
                true => tr("This file is outside of the repository"),
                false => tr("This file is outside of the folder"),
            };
            return Some(banner("triangle-alert", text, ORANGE, ORANGE_TINT));
        }
        if let Some(unmerged) = self.unmerged { return Some(self.render_unmerged(unmerged)); }
        if let Document::Diff { change, .. } = &self.document && change.submodule.is_some() {
            return Some(self.render_submodule(change, cx));
        }
        let Some(Sheet::Diff(diff)) = &self.sheet else { return None };
        Some(banner("info", diff.read(cx).sameness()?, LINK, BLUE_TINT))
    }

    /// Over the commits of a submodule: what they are, and the way to its own history.
    fn render_submodule(&self, change: &FileChange, cx: &App) -> Div {
        let model: Entity<RepoModel> = self.model.clone();
        let folder: PathBuf = native_path(&model.read(cx).workdir, &change.path);
        let bar: Div = banner("folder-git-2", tr("Submodule: another repository, of which this one follows a commit"), LINK, BLUE_TINT);
        bar.child(div().flex_1()).when(folder.join(".git").exists(), |bar| {
            bar.child(text_link("open-submodule", tr("Open the submodule")).on_click(move |_, _, cx| {
                model.update(cx, |_, cx| cx.emit(ModelEvent::OpenRepository(folder.clone())));
            }))
        })
    }

    /// Over a file in conflict that is not shown as a merge: how to resolve it.
    fn render_unmerged(&self, unmerged: Unmerged) -> Div {
        let text: &str = match unmerged {
            Unmerged::Markers => tr("This file has conflicts: keep the right lines, and delete the markers of Git"),
            Unmerged::Deleted { by_yours: false } => tr("You changed this file, they deleted it"),
            Unmerged::Deleted { by_yours: true } => tr("You deleted this file, they changed it"),
            Unmerged::NotText => tr("Both sides changed this file, and only one version can be kept"),
        };
        let bar: Div = banner("triangle-alert", text, RED, RED_TINT).child(div().flex_1());
        let accept = |id: &'static str, label: &'static str, is_yours: bool| {
            let (model, path): (Entity<RepoModel>, String) = (self.model.clone(), self.document.path().to_owned());
            text_link(id, label).on_click(move |_, _, cx| {
                model.update(cx, |model, cx| model.accept_side(vec![path.clone()], is_yours, cx));
            })
        };
        let (yours, theirs): (&str, &str) = match unmerged {
            Unmerged::Markers => {
                // as low as the banner lets them be
                let buttons = view_buttons(ConflictView::Markers).map(|button| button.size(px(22.)).rounded(px(4.)));
                return bar.child(div().flex().gap(px(2.)).children(buttons));
            }
            Unmerged::Deleted { by_yours: false } => (tr("Keep the file"), tr("Delete the file")),
            Unmerged::Deleted { by_yours: true } => (tr("Delete the file"), tr("Keep the file")),
            Unmerged::NotText => (tr("Accept yours"), tr("Accept theirs")),
        };
        bar.child(accept("accept-yours", yours, true)).child(accept("accept-theirs", theirs, false))
    }

    fn render_visual(&self, cx: &App) -> AnyElement {
        if let Some(error) = &self.visual_error { return empty_state(error.clone()).into_any_element(); }
        if let Some(pictures) = &self.pictures { return pictures.render().into_any_element(); }
        div().size_full().children(self.pages.as_ref().map(|pages| pages.render(cx))).into_any_element()
    }
}

/// Merge of a file in conflict. Without any, `unmerged` tells why.
fn read_merge(
    workdir: &Path,
    change: &FileChange,
    operation: Option<Operation>,
    conflicts: ConflictView,
    unmerged: &mut Option<Unmerged>,
) -> Result<Option<(Box<Merge>, TextFile)>> {
    let reading: Option<Reading> = memory::on_own_thread(|| merge::read(workdir, &change.path, operation))?;
    *unmerged = match reading {
        Some(Reading::Texts(merge, file)) if conflicts == ConflictView::Panes => return Ok(Some((merge, file))),
        Some(Reading::Texts(..)) => Some(Unmerged::Markers),
        Some(Reading::Deleted { by_yours }) => Some(Unmerged::Deleted { by_yours }),
        Some(Reading::NotText) => Some(Unmerged::NotText),
        None => None,
    };
    Ok(None)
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
            let version: Version = Version::on_disk(workdir, path).context(later("This file is not there anymore"))?;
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
            let version: Version = Version::on_disk(workdir, path).context(later("This file is not there anymore"))?;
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
    path: &str,
    repository: Option<(Option<&FileChange>, Option<Arc<Committed>>)>,
) -> Result<Body> {
    let content: Vec<u8> = std::fs::read(workdir.join(path)).context(later("This file is not there anymore"))?;
    let file: TextFile = match text::parse(&content) {
        Ok(file) => file,
        Err(reason) => {
            return Ok(match diff::notice_of(&content) {
                Some(notice) => Body::Notice(format!("{}, {}", tr(notice), weight(content.len() as u64))),
                None => Body::File(TextFile::show(&content), Role::File(Some(reason)), None),
            });
        }
    };
    let committed: Option<Arc<Committed>> = match repository {
        // the file can still be edited without its marks
        Some((change, known)) => Committed::read(workdir, path, change, known).unwrap_or_default(),
        None => None,
    };
    Ok(Body::File(file, Role::File(None), committed))
}

fn with_weights(notice: &str, workdir: &Path, document: &Document) -> String {
    if ![diff::BINARY, diff::TOO_LARGE].contains(&notice) { return notice.to_owned(); }
    weights(workdir, document).map_or_else(|_| tr(notice).to_owned(), |weights| format!("{}, {weights}", tr(notice)))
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

impl Focusable for DiffPanel {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view: Div = div().size_full().track_focus(&self.focus);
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
        view.flex()
            .flex_col()
            .children(self.render_banner(cx))
            .child(div().relative().flex_1().min_h_0().child(content).children(self.render_selector(window, cx)))
    }
}

