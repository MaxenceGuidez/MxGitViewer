//! Text of a file. The one of the working tree is edited, and saved by itself: bars beside the line numbers show what
//! changed since the last commit. Each side of a diff, and each text of a merge, is one of these too.

use super::blame_column::{self, BlameColumn, BlameEvent};
use super::highlight::{Highlighter, Spans, Syntax};
use super::layout::is_simple;
use super::model::{Document, ModelEvent, RepoModel};
use super::outline::{Fold, Guide, Lexer, Outline, Pair, indentation};
use super::search_bar::{Criteria, Finder, Found, Searchable};
use super::shortcuts::Shortcut;
use super::theme::*;
use super::widgets::{MenuEntry as _, button, icon, icon_button, separator};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Div, Entity, EventEmitter, FocusHandle, Focusable as _, HighlightStyle,
    HitboxBehavior, InteractiveElement as _, IntoElement, KeyDownEvent, KeystrokeEvent, MouseButton, ParentElement as _, PathBuilder, Pixels,
    Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, Window, anchored,
    canvas, deferred, div, fill, point, prelude::FluentBuilder as _, px, relative, size,
};
use gpui_base::input::{DiagnosticColors, InputEditorStyle, SearchMatcher};
use gpui_component::{ActiveTheme as _, Sizable as _};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{
    Copy, Cut, Editor, EditorState, Escape, FoldRange, GutterColumn, GutterStyle, HighlightStyleResolver, InputEdit, InputEvent,
    InputHighlighter, InputHighlighterFactory, InputHit, InputHitArea, OverviewRulerDecoration,
    OverviewRulerDecorationCollection, Paste, Position, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, Redo,
    Rope, RopeExt as _, SelectAll, TabSize, Undo,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use mx_git_viewer::filesystem::text::{self, Fingerprint, Format, NotEditable, Saved, TextFile};
use mx_git_viewer::git::blame::Target;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::line_changes::{Committed, LineChange, LineChangeKind};
use mx_git_viewer::git::merge::{Answer, Merge};
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::logs;
use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Empty rows that let the last line leave the bottom of the panel.
const END_GAP_ROWS: usize = 5;
/// How long a refused edit is explained.
const HINT_DELAY: Duration = Duration::from_secs(2);
/// Pause in the typing after which the file is saved.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// Larger texts are compared in the background.
pub const SMALL_TEXT: usize = 128 * 1024;
/// Room for the marks, which grow under the mouse.
const STRIP_WIDTH: Pixels = px(15.);
/// From the left of a mark to the line that separates the text.
const MARK_INSET: Pixels = px(12.);
/// Between that line and the text: the guide of the first column, next to the cursor instead of under it.
const TEXT_GAP: Pixels = px(1.);
/// Between the numbers and the text of a side of a diff, where no line separates them.
const SIDE_GAP: Pixels = px(14.);
const MARK_WIDTH: Pixels = px(4.);
const WIDE_MARK_WIDTH: Pixels = px(8.);
/// Half of the height of the triangle that stands for deleted lines.
pub const NOT_COMMITTED: &str = later("No commit has this file yet");
const TRIANGLE_SIDE: Pixels = px(5.);

pub enum FileEditorEvent {
    Edited,
    Scrolled,
    /// Bars over the text came or went, or the column beside it changed.
    Arranged,
    /// The content of the disk is needed.
    Reload,
    /// The user wants the blame of both sides of a diff, or to hide it.
    Blame(bool),
}

/// What a text is there for. One that comes with a reason cannot be edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    File(Option<NotEditable>),
    /// Beside the other version. Nothing folds, so that both stay level.
    Side(Option<NotEditable>),
}

impl Role {
    fn refusal(self) -> Option<NotEditable> {
        let (Self::File(refusal) | Self::Side(refusal)) = self;
        refusal
    }

    fn is_file(self) -> bool {
        matches!(self, Self::File(_))
    }
}

/// What was last written by this application, or read. Held while the file is written.
struct Disk {
    known: Fingerprint,
    /// Rank of the last save. An older one that comes late is dropped.
    save: usize,
}

pub struct FileEditor {
    model: Entity<RepoModel>,
    path: String,
    role: Role,
    /// The text is the result of this merge: the disk has markers around the conflicts without an answer.
    merge: Option<Rc<RefCell<Merge>>>,
    pub state: Entity<EditorState>,
    format: Format,
    disk: Arc<Mutex<Disk>>,
    /// Text of the file on the disk.
    disk_text: Rope,
    /// Saves asked since the start.
    saves: usize,
    is_saving: bool,
    /// Something else changed the file while it had edits of its own.
    is_conflicted: bool,
    /// The next content of the disk replaces the edits.
    takes_disk: bool,
    save_task: Option<Task<()>>,
    /// Line to show the changes at, once the file is saved.
    diff_line: Option<usize>,
    committed: Option<Arc<Committed>>,
    changes: Vec<LineChange>,
    changes_task: Option<Task<()>>,
    /// Who wrote each line, once asked for.
    blame: Option<Entity<BlameColumn>>,
    /// The blame goes on the right of the text.
    pub is_blame_after: bool,
    /// Whether the diff that this side belongs to can have a blame. None out of a diff.
    pub diff_blame: Option<Result<(), &'static str>>,
    ruler: OverviewRulerDecorationCollection,
    /// Shared with the colors of the editor.
    lexer: Rc<RefCell<Lexer>>,
    outline_task: Option<Task<()>>,
    /// Selection that `pair` was looked for.
    selection: Range<usize>,
    /// Brackets at the cursor.
    pair: Option<Pair>,
    brackets: RangeDecorationCollection,
    /// Starts of the folded blocks.
    folded: RangeDecorationCollection,
    /// Length and lines of the text that they were marked in.
    folded_in: (usize, usize),
    /// Change under the mouse.
    hovered: Option<usize>,
    /// Change whose menu is open, and where it is once the text is laid out.
    opened: Option<usize>,
    menu_place: Option<Point<Pixels>>,
    top_row: usize,
    /// Match that the search is at.
    found: Option<Range<usize>>,
    finder: Finder,
    /// Of the text and its search.
    focus: FocusHandle,
    /// Room that the bars take over the text, at least.
    room: Pixels,
    /// Where the user tried to edit a text that is only displayed.
    hint: Option<Point<Pixels>>,
    hint_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FileEditorEvent> for FileEditor {}

fn highlighter_factory(lexer: &Rc<RefCell<Lexer>>) -> InputHighlighterFactory {
    let lexer: Rc<RefCell<Lexer>> = lexer.clone();
    Rc::new(move |_| Some(Box::new(EditorHighlighter { lexer: lexer.clone() })))
}

impl FileEditor {
    pub fn new(
        model: Entity<RepoModel>,
        path: String,
        file: TextFile,
        committed: Option<Arc<Committed>>,
        role: Role,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let indentation: Option<usize> = text::indentation(&file.text);
        let tab_size: usize = indentation.unwrap_or(4);
        let lexer: Rc<RefCell<Lexer>> = Rc::new(RefCell::new(Lexer::new(Syntax::of(&path), tab_size)));
        let factory: InputHighlighterFactory = highlighter_factory(&lexer);
        let state: Entity<EditorState> = cx.new(|cx| {
            let mut state: EditorState = EditorState::new(window, cx)
                .soft_wrap(false)
                .folding(role.is_file())
                .auto_close(false)
                // `SearchBar` does it
                .searchable(false)
                .smart_indent(false)
                // drawn here, to follow the brackets
                .indent_guides(false)
                .match_brackets(false)
                .active_line_only_when_focused(true)
                .scroll_beyond_last_line(Some(END_GAP_ROWS))
                .tab_size(TabSize { tab_size, hard_tabs: indentation.is_none() })
                .default_value(file.text);
            state.set_highlighter_factory(factory, cx);
            state.set_context_menu_enabled(false);
            if role.is_file() {
                state = state
                    .gutter_order([GutterColumn::Decorations, GutterColumn::FoldIcons, GutterColumn::LineNumbers])
                    .gutter_decorations_width(STRIP_WIDTH);
                // stays empty: it only keeps the room of the marks, drawn here for their shapes
                state.create_gutter_decorations_collection(Vec::new(), cx);
            }
            state
        });
        let ruler: OverviewRulerDecorationCollection =
            state.update(cx, |state, cx| state.create_overview_ruler_decorations_collection(Vec::new(), cx));
        let brackets: RangeDecorationCollection =
            state.update(cx, |state, cx| state.create_range_decorations_collection(Vec::new(), cx));
        let folded: RangeDecorationCollection = state.update(cx, |state, cx| {
            let drawn: Rc<RefCell<Lexer>> = lexer.clone();
            state.set_fold_placeholder_renderer(Some(Rc::new(move |row| render_folded(&drawn.borrow(), row))), cx);
            state.create_range_decorations_collection(Vec::new(), cx)
        });
        let mut subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&state, |this, _, event, cx| match event {
                InputEvent::Change => this.on_edit(cx),
                InputEvent::Blur => this.save(cx),
                _ => {}
            }),
            cx.observe(&state, |this, state, cx| {
                let row: usize = top_row(state.read(cx));
                if this.top_row != row {
                    this.top_row = row;
                    cx.emit(FileEditorEvent::Scrolled);
                }
                this.unfold_found(cx);
                if this.finder.is_open() {
                    this.show_found(cx);
                }
                if state.read(cx).selected_range() != this.selection {
                    this.hint = None;
                    this.match_brackets(cx);
                }
                let folds: &[FoldRange] = state.read(cx).display_map().folded_ranges();
                if !folds.iter().map(|fold| fold.start_line).eq(this.lexer.borrow().folded.iter().copied()) {
                    this.mark_folded(cx);
                }
            }),
            cx.observe_window_activation(window, |this, _, cx| this.save(cx)),
            cx.on_release(|this, cx| {
                this.save_now(cx);
            }),
            cx.on_app_quit(|this, cx| {
                this.save_now(cx);
                async {}
            }),
        ];
        if role.refusal().is_some() {
            subscriptions.push(cx.observe_keystrokes(Self::explain));
        }
        let focus: FocusHandle = cx.focus_handle();
        if !role.is_file() {
            // around the text: the cursor of a diff never goes away
            subscriptions.push(cx.on_focus(&focus, window, |this, window, cx| this.focus_text(window, cx)));
        }
        let disk_text: Rope = state.read(cx).text().clone();
        super::theme::on_change(cx, |this: &mut Self, cx| {
            this.color_folded(cx);
            this.color_brackets(cx);
            this.color_ruler(cx);
        });
        let mut editor: Self = Self {
            model,
            path,
            role,
            merge: None,
            state,
            format: file.format,
            disk: Arc::new(Mutex::new(Disk { known: file.fingerprint, save: 0 })),
            disk_text,
            saves: 0,
            is_saving: false,
            is_conflicted: false,
            takes_disk: false,
            save_task: None,
            diff_line: None,
            committed,
            changes: Vec::new(),
            changes_task: None,
            blame: None,
            is_blame_after: false,
            diff_blame: None,
            ruler,
            lexer,
            outline_task: None,
            selection: 0..0,
            pair: None,
            brackets,
            folded,
            folded_in: (0, 0),
            hovered: None,
            opened: None,
            menu_place: None,
            top_row: 0,
            found: None,
            finder: Finder::default(),
            focus,
            room: px(0.),
            hint: None,
            hint_task: None,
            _subscriptions: subscriptions,
        };
        editor.compare(cx);
        editor.outline_later(cx);
        editor
    }

    /// Editor of the result of a merge. `file` is the one on the disk.
    pub fn for_merge(
        model: Entity<RepoModel>,
        path: String,
        file: TextFile,
        merge: Rc<RefCell<Merge>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let disk_text: Rope = Rope::from(file.text.as_str());
        let result: TextFile = TextFile { text: merge.borrow().result().to_owned(), ..file };
        let mut editor: Self = Self::new(model, path, result, None, Role::Side(None), window, cx);
        editor.disk_text = disk_text;
        editor.merge = Some(merge);
        editor
    }

    /// What the disk gets.
    fn content(&self, cx: &App) -> Rope {
        match &self.merge {
            Some(merge) => Rope::from(merge.borrow().disk().as_str()),
            None => self.state.read(cx).text().clone(),
        }
    }

    /// Gives an answer to some conflicts of the merge.
    pub fn resolve(&mut self, conflicts: &[usize], answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(merge) = &self.merge else { return };
        let result: String = merge.borrow_mut().resolve(conflicts, answer);
        let Some(edit) = replacement(&self.text(cx), &result) else {
            self.on_edit(cx);
            return;
        };
        self.state.update(cx, |state, cx| {
            let scroll: Point<Pixels> = state.scroll_offset();
            state.replace_ranges([edit], window, cx);
            state.set_scroll_offset(scroll, cx);
        });
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// Tells why nothing happens when the user edits a text that is only displayed.
    fn explain(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.focus_handle(cx).is_focused(window) { return; }
        let is_command: bool = event.keystroke.modifiers.secondary(cx) && !event.keystroke.modifiers.alt;
        let is_edit: bool = match event.keystroke.key.as_str() {
            "v" | "x" | "z" | "y" if is_command => true,
            "backspace" | "delete" | "enter" | "tab" => true,
            _ => !is_command && event.keystroke.key_char.is_some(),
        };
        if !is_edit { return; }
        let state: &EditorState = self.state.read(cx);
        let row: usize = state.text().offset_to_position(state.cursor()).line as usize;
        let place: Bounds<Pixels> = state
            .range_to_bounds(&(state.cursor()..state.cursor()))
            .or_else(|| state.row_bounds(row))
            .unwrap_or_else(|| state.input_bounds());
        self.hint = Some(point(place.left(), place.top() + LINE_HEIGHT));
        self.hint_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HINT_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.hint = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    /// Place in the text of the first line on screen.
    pub fn top_offset(&self, cx: &App) -> usize {
        let text: &Rope = self.state.read(cx).text();
        text.line_start_offset(self.top_row.min(text.lines_len().saturating_sub(1)))
    }

    /// Line of the cursor, counted from zero.
    pub fn line(&self, cx: &App) -> usize {
        self.state.read(cx).cursor_position().line as usize
    }

    /// Puts the cursor at the start of a line.
    pub fn go_to_line(&self, line: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let position: usize = state.text().line_start_offset(line.min(state.text().lines_len().saturating_sub(1)));
            state.set_selected_range(position..position, cx);
        });
    }

    pub fn focus_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn focus_line(&self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_line(line, cx);
        self.focus_text(window, cx);
    }

    /// Whether the line of the cursor is told from the others while something else has the focus.
    pub fn keep_active_line(&self, is_kept: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.set_active_line_only_when_focused(!is_kept, window, cx));
    }

    /// Scrolls to the current match, if it is out of sight.
    fn show_match(&mut self, cx: &mut Context<Self>) {
        let state: &EditorState = self.state.read(cx);
        let matcher: &SearchMatcher = &state.search_session().matcher;
        let Some(found) = matcher.current().and_then(|index| matcher.matched_ranges().get(index).cloned()) else { return };
        let row: usize = state.text().offset_to_position(found.start.min(state.text().len())).line as usize;
        let shown: Range<usize> = state.visible_row_range().unwrap_or_default();
        // the last one can be cut
        if (shown.start..shown.end.saturating_sub(1)).contains(&row) { return; }
        self.go_to_next(true, cx);
        self.go_to_next(false, cx);
    }

    fn replace_all(&self, replacement: &str, window: &mut Window, cx: &mut Context<Self>) -> usize {
        self.state.update(cx, |state, cx| {
            let scroll: Point<Pixels> = state.scroll_offset();
            let count: usize = state.replace_all_search_matches(replacement, window, cx);
            state.set_scroll_offset(scroll, cx);
            count
        })
    }

    /// Unfolds what hides the match that the search goes to.
    fn unfold_found(&mut self, cx: &mut Context<Self>) {
        let state: &EditorState = self.state.read(cx);
        let session = state.search_session();
        let found: Option<Range<usize>> = match session.is_active() {
            true => session.matcher.current().and_then(|index| session.matcher.matched_ranges().get(index).cloned()),
            false => None,
        };
        if self.found == found { return; }
        self.found = found.clone();
        let Some(found) = found else { return };
        let place: Position = state.text().offset_to_position(found.start.min(state.text().len()));
        if state.display_map().is_buffer_line_hidden(place.line as usize) {
            self.state.update(cx, |state, cx| state.unfold_at(place, cx));
        }
    }

    /// Room that bars take over the text.
    pub fn bars_height(&self, cx: &App) -> Pixels {
        let strips: usize = usize::from(self.is_conflicted) + usize::from(self.reason().is_some());
        self.finder.height(cx) + TOOLBAR_HEIGHT * strips as f32
    }

    /// Keeps the text level with another one.
    pub fn set_room(&mut self, room: Pixels) {
        self.room = room;
    }

    /// Said over a file that cannot be edited.
    fn reason(&self) -> Option<&'static str> {
        self.role.refusal().filter(|_| self.role.is_file()).map(|refusal| refusal.0)
    }

    pub fn committed(&self) -> Option<Arc<Committed>> {
        self.committed.clone()
    }

    /// Tells `follow_disk` whether the file was written since it was read.
    pub fn saves(&self) -> usize {
        self.saves
    }

    /// Goes on with the same file at another path.
    pub fn set_path(&mut self, path: String, cx: &mut Context<Self>) {
        let tab_size: usize = self.lexer.borrow().tab;
        self.lexer = Rc::new(RefCell::new(Lexer::new(Syntax::of(&path), tab_size)));
        let factory: InputHighlighterFactory = highlighter_factory(&self.lexer);
        let drawn: Rc<RefCell<Lexer>> = self.lexer.clone();
        self.state.update(cx, |state, cx| {
            state.set_highlighter_factory(factory, cx);
            state.set_fold_placeholder_renderer(Some(Rc::new(move |row| render_folded(&drawn.borrow(), row))), cx);
        });
        self.path = path;
        self.outline_later(cx);
    }

    pub fn is_edited(&self, cx: &App) -> bool {
        self.role.refusal().is_none() && self.content(cx) != self.disk_text
    }

    fn set_conflicted(&mut self, is_conflicted: bool, cx: &mut Context<Self>) {
        if self.is_conflicted == is_conflicted { return; }
        self.is_conflicted = is_conflicted;
        cx.emit(FileEditorEvent::Arranged);
        cx.notify();
    }

    fn on_edit(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        if let Some(merge) = &self.merge {
            merge.borrow_mut().follow(&self.text(cx));
        }
        self.compare(cx);
        self.outline_later(cx);
        self.match_brackets(cx);
        self.mark_folded(cx);
        cx.emit(FileEditorEvent::Edited);
        cx.notify();
        if self.is_edited(cx) {
            self.save_later(cx);
        }
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        }));
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        // the end of a save looks for newer edits
        if self.is_saving || self.is_conflicted || !self.is_edited(cx) { return; }
        self.write(false, cx);
    }

    fn write(&mut self, is_forced: bool, cx: &mut Context<Self>) {
        if self.role.refusal().is_some() { return; }
        self.is_saving = true;
        self.saves += 1;
        let text: Rope = self.content(cx);
        let (disk, format, save): (Arc<Mutex<Disk>>, Format, usize) = (self.disk.clone(), self.format, self.saves);
        let path: PathBuf = self.model.read(cx).workdir.join(&self.path);
        let written: Rope = text.clone();
        let job: Task<Result<Saved>> =
            cx.background_executor().spawn(async move { write(&disk, &path, format, &written, save, is_forced) });
        cx.spawn(async move |this, cx| {
            let result: Result<Saved> = job.await;
            let _ = this.update(cx, |this, cx| {
                this.is_saving = false;
                match result {
                    Ok(Saved::Done(_)) => {
                        logs::info(format_args!("Saved {}, {} bytes", this.path, text.len()));
                        this.disk_text = text;
                        if this.is_edited(cx) {
                            this.save_later(cx);
                        } else if let Some(line) = this.diff_line.take() {
                            this.open_diff(line, cx);
                        }
                    }
                    Ok(Saved::Changed) => {
                        logs::warning(format_args!("{} changed on the disk while it was edited", this.path));
                        this.set_conflicted(true, cx);
                    }
                    // the next edit tries again
                    Err(error) => {
                        this.model.update(cx, |model, cx| model.notice(format!("{error:#}"), true, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves before going on, for an editor about to be closed. Returns whether nothing would be lost.
    pub fn save_now(&mut self, cx: &App) -> bool {
        if !self.is_edited(cx) && !self.is_saving { return true; }
        if self.is_conflicted { return false; }
        self.saves += 1;
        let text: Rope = self.content(cx);
        let path: PathBuf = self.model.read(cx).workdir.join(&self.path);
        let is_saved: bool =
            matches!(write(&self.disk, &path, self.format, &text, self.saves, false), Ok(Saved::Done(_)));
        if is_saved {
            logs::info(format_args!("Saved {}, {} bytes", self.path, text.len()));
            self.disk_text = text;
        }
        is_saved
    }

    /// Takes what is on the disk. Returns false when it was read too early to be used.
    pub fn follow_disk(
        &mut self,
        file: TextFile,
        committed: Option<Arc<Committed>>,
        saves: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_same_version: bool = match (&self.committed, &committed) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !is_same_version {
            self.committed = committed;
            self.compare(cx);
            let target: Target = self.committed_target(cx);
            match &self.blame {
                Some(_) if self.committed.is_none() => self.blame = None,
                Some(blame) => blame.update(cx, |blame, cx| blame.start_over(target, cx)),
                None => {}
            }
        }
        if self.is_saving || self.saves != saves { return false; }
        let is_known: bool = self.disk.lock().is_ok_and(|disk| disk.known == file.fingerprint);
        if is_known && !self.takes_disk { return true; }
        if self.is_edited(cx) && !self.takes_disk {
            self.set_conflicted(true, cx);
            return true;
        }
        self.takes_disk = false;
        self.set_conflicted(false, cx);
        self.format = file.format;
        self.disk_text = Rope::from(file.text.as_str());
        if let Ok(mut disk) = self.disk.lock() {
            disk.known = file.fingerprint;
        }
        let old: String = self.text(cx);
        let new: String = match &self.merge {
            Some(merge) => merge.borrow_mut().follow_disk(&file.text).to_owned(),
            None => file.text,
        };
        if let Some(edit) = replacement(&old, &new) {
            self.state.update(cx, |state, cx| {
                let scroll: Point<Pixels> = state.scroll_offset();
                state.replace_ranges([edit], window, cx);
                state.set_scroll_offset(scroll, cx);
            });
        }
        cx.notify();
        true
    }

    /// Finds the blocks of a large text. The ones of a small text are always up to date.
    fn outline_later(&mut self, cx: &mut Context<Self>) {
        self.outline_task = None;
        let text: Rope = self.state.read(cx).text().clone();
        if text.len() <= SMALL_TEXT { return; }
        let (syntax, tab): (Syntax, usize) = (self.lexer.borrow().syntax, self.lexer.borrow().tab);
        let read: Task<Outline> =
            cx.background_executor().spawn(async move { Outline::read(&text.to_string(), syntax, tab) });
        self.outline_task = Some(cx.spawn(async move |this, cx| {
            let outline: Outline = read.await;
            let _ = this.update(cx, |this, cx| {
                let folds: Vec<FoldRange> = outline.ranges();
                this.lexer.borrow_mut().outline = outline;
                this.state.update(cx, |state, cx| state.apply_highlighter_fold_candidates(folds, cx));
            });
        }));
    }

    /// Colors what a folded block keeps of its first line. The editor draws the rest after it.
    fn mark_folded(&mut self, cx: &mut Context<Self>) {
        let text: &Rope = self.state.read(cx).text();
        let (old, new): ((usize, usize), (usize, usize)) = (self.folded_in, (text.len(), text.lines_len()));
        self.folded_in = new;
        if old.1 == new.1 && old.0 != new.0 {
            // the editor opens the blocks whose first line is edited
            let rows: Vec<usize> = self.lexer.borrow().folded.clone();
            self.state.update(cx, |state, cx| {
                for row in rows {
                    if !state.display_map().is_folded_at(row) {
                        state.set_folded(row, true, cx);
                    }
                }
            });
        }
        let state: &EditorState = self.state.read(cx);
        let mut lexer = self.lexer.borrow_mut();
        lexer.folded = state.display_map().folded_ranges().iter().map(|fold| fold.start_line).collect();
        drop(lexer);
        self.color_folded(cx);
    }

    fn color_folded(&mut self, cx: &mut Context<Self>) {
        let text: &Rope = self.state.read(cx).text();
        let lexer = self.lexer.borrow();
        let marks: Vec<RangeDecoration> = lexer
            .folded
            .iter()
            .filter(|row| **row < text.lines_len())
            .filter_map(|&row| {
                let start: usize = text.line_start_offset(row) + lexer.outline.fold_at(row)?.open?;
                let end: usize = text.line_end_offset(row).max(start);
                let mark: RangeDecoration = RangeDecoration::new(start..end);
                Some(mark.with_style(RangeDecorationStyle::Fill).with_color(rgb(FOLDED).into()))
            })
            .collect();
        drop(lexer);
        self.folded.set(marks, cx);
        cx.notify();
    }

    fn match_brackets(&mut self, cx: &mut Context<Self>) {
        let state: &EditorState = self.state.read(cx);
        self.selection = state.selected_range();
        let mut lexer = self.lexer.borrow_mut();
        // the colors are not drawn yet
        let is_ready: bool = lexer.text.len() == state.text().len();
        let pair: Option<Pair> = if is_ready { lexer.pair_at(&self.selection) } else { None };
        drop(lexer);
        if self.pair == pair { return; }
        self.pair = pair;
        self.color_brackets(cx);
    }

    fn color_brackets(&mut self, cx: &mut Context<Self>) {
        let of = |start: usize| {
            RangeDecoration::new(start..start + 1).with_style(RangeDecorationStyle::Fill).with_color(rgb(BRACKET).into())
        };
        let brackets: Vec<RangeDecoration> = self.pair.iter().flat_map(|pair| [of(pair.open), of(pair.close)]).collect();
        self.brackets.set(brackets, cx);
        cx.notify();
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        self.changes_task = None;
        let Some(committed) = self.committed.clone() else {
            self.set_changes(Vec::new(), cx);
            return;
        };
        let text: Rope = self.state.read(cx).text().clone();
        if text.len() <= SMALL_TEXT {
            self.set_changes(committed.changes(&text.to_string()), cx);
            return;
        }
        let compare: Task<Vec<LineChange>> =
            cx.background_executor().spawn(async move { committed.changes(&text.to_string()) });
        self.changes_task = Some(cx.spawn(async move |this, cx| {
            let changes: Vec<LineChange> = compare.await;
            let _ = this.update(cx, |this, cx| this.set_changes(changes, cx));
        }));
    }

    fn set_changes(&mut self, changes: Vec<LineChange>, cx: &mut Context<Self>) {
        if self.changes == changes { return; }
        self.changes = changes;
        if let Some(blame) = self.blame.as_ref().filter(|_| self.role.is_file()) {
            blame.update(cx, |blame, cx| blame.set_changes(self.changes.clone(), cx));
        }
        self.hovered = None;
        self.opened = None;
        self.color_ruler(cx);
    }

    fn color_ruler(&mut self, cx: &mut Context<Self>) {
        let text: &Rope = self.state.read(cx).text();
        let last: usize = text.lines_len().saturating_sub(1);
        let marks: Vec<OverviewRulerDecoration> = self
            .changes
            .iter()
            .map(|change| {
                let start: usize = text.line_start_offset(change.after.start.min(last));
                let end: usize = text.line_end_offset(change.after.end.saturating_sub(1).clamp(change.after.start.min(last), last));
                OverviewRulerDecoration::new(start..end).with_color(rgb(color_of(change.kind())).into())
            })
            .collect();
        self.ruler.set(marks, cx);
        cx.notify();
    }

    /// The file in the last commit.
    fn committed_target(&self, cx: &App) -> Target {
        let old: Option<String> = self.model.read(cx).change_of(&self.path).and_then(|change| change.old_path.clone());
        Target { commit: None, names: old.into_iter().chain([self.path.clone()]).collect() }
    }

    /// Why nobody can be named beside this text.
    pub fn blame_refusal(&self) -> Option<&'static str> {
        match self.role {
            Role::File(Some(_)) => Some(tr("Only texts that can be edited have it")),
            Role::File(None) => self.committed.is_none().then_some(NOT_COMMITTED),
            Role::Side(_) => self.diff_blame.and_then(Result::err),
        }
    }

    pub fn is_blamed(&self) -> bool {
        self.blame.is_some()
    }

    pub fn is_blaming(&self, cx: &App) -> bool {
        self.blame.as_ref().is_some_and(|blame| blame.read(cx).is_reading())
    }

    pub fn set_blamed(&mut self, is_blamed: bool, cx: &mut Context<Self>) {
        if self.is_blamed() == is_blamed || (is_blamed && self.blame_refusal().is_some()) { return; }
        let target: Option<Target> = is_blamed.then(|| self.committed_target(cx));
        self.show_blame(target, self.changes.clone(), cx);
    }

    /// Shows who wrote the lines of a version, or nobody. `changes` lead from it to the text.
    pub fn show_blame(&mut self, target: Option<Target>, changes: Vec<LineChange>, cx: &mut Context<Self>) {
        let Some(target) = target else {
            if self.blame.take().is_some() {
                cx.emit(FileEditorEvent::Arranged);
                cx.notify();
            }
            return;
        };
        if let Some(blame) = &self.blame {
            return blame.update(cx, |blame, cx| blame.set_changes(changes, cx));
        }
        let (model, state): (Entity<RepoModel>, Entity<EditorState>) = (self.model.clone(), self.state.clone());
        let is_after: bool = self.is_blame_after;
        let blame: Entity<BlameColumn> = cx.new(|cx| BlameColumn::new(model, state, target, changes, is_after, cx));
        cx.subscribe(&blame, |this, _, event, cx| match event {
            BlameEvent::Activity => cx.emit(FileEditorEvent::Arranged),
            BlameEvent::Closed => this.ask_blame(false, cx),
        })
        .detach();
        self.blame = Some(blame);
        cx.emit(FileEditorEvent::Arranged);
        cx.notify();
    }

    fn ask_blame(&mut self, is_blamed: bool, cx: &mut Context<Self>) {
        match self.role {
            Role::File(_) => self.set_blamed(is_blamed, cx),
            Role::Side(_) => cx.emit(FileEditorEvent::Blame(is_blamed)),
        }
    }

    /// Reads who wrote the lines again, if there are other commits.
    pub fn follow_blame(&self, cx: &mut Context<Self>) {
        self.follow_blame_of(self.committed_target(cx), false, cx);
    }

    /// Same for another version. `is_new` when its text is not the one that was looked at.
    pub fn follow_blame_of(&self, target: Target, is_new: bool, cx: &mut Context<Self>) {
        let Some(blame) = &self.blame else { return };
        blame.update(cx, |blame, cx| if is_new { blame.start_over(target, cx) } else { blame.follow(target, cx) });
    }

    /// Room of the blame on the right of the text.
    pub fn room_after(&self) -> Pixels {
        if self.is_blamed() && self.is_blame_after { blame_column::WIDTH } else { px(0.) }
    }

    /// Change whose mark is at a place of the window.
    fn change_at(&self, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let state: &EditorState = self.state.read(cx);
        let hit: InputHit = state.hit_test(position)?;
        if !matches!(hit.area, InputHitArea::Gutter { column: Some(GutterColumn::Decorations), .. }) { return None; }
        let left: Pixels = separator_left(state)? - MARK_INSET;
        let is_there = |change: &LineChange| {
            let Some(mark) = mark_bounds(state, change, left) else { return false };
            // deleted lines are between two others
            let reach: Pixels = if change.kind() == LineChangeKind::Deleted { LINE_HEIGHT / 2. } else { px(0.) };
            position.y >= mark.top() - reach && position.y < mark.bottom() + reach
        };
        // deleted lines have the smallest mark
        let deleted: Option<usize> = self
            .changes
            .iter()
            .position(|change| change.kind() == LineChangeKind::Deleted && is_there(change));
        deleted.or_else(|| self.changes.iter().position(is_there))
    }

    /// Opens the menu of a change, and brings it to the middle of the panel when it is out of sight.
    fn open_change(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = self.changes.get(index).cloned() else { return };
        self.opened = Some(index);
        self.state.update(cx, |state, cx| {
            state.focus(window, cx);
            let row: u32 = change.after.start as u32;
            let was_folded: bool = state.unfold_at(Position::new(row, 0), cx);
            let visible: Range<usize> = state.visible_row_range().unwrap_or_default();
            // the menu needs room under the change
            let margin: usize = 8;
            let is_visible: bool = !was_folded
                && change.after.start >= visible.start && change.after.end.max(change.after.start) + margin <= visible.end;
            let scroll: Point<Pixels> = state.scroll_offset();
            let position: usize = state.text().line_start_offset(change.after.start.min(state.text().lines_len().saturating_sub(1)));
            state.set_selected_range(position..position, cx);
            if is_visible {
                state.set_scroll_offset(scroll, cx);
                return;
            }
            let half: Pixels = state.input_bounds().size.height / 3.;
            let top: Pixels = (LINE_HEIGHT * state.display_map().buffer_line_to_display_row(change.after.start) as f32 - half).max(px(0.));
            state.set_scroll_offset(point(px(0.), -top), cx);
        });
        cx.notify();
    }

    fn roll_back(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = None;
        let (Some(change), Some(committed)) = (self.changes.get(index), &self.committed) else { return };
        let text: String = self.text(cx);
        // the text can be ahead of its marks
        if self.changes_task.is_some() && !committed.changes(&text).contains(change) { return; }
        let edit: (Range<usize>, String) = committed.rollback(change, &text);
        self.state.update(cx, |state, cx| {
            let scroll: Point<Pixels> = state.scroll_offset();
            state.replace_ranges([edit], window, cx);
            state.set_scroll_offset(scroll, cx);
        });
        cx.notify();
    }

    fn show_diff(&mut self, index: usize, cx: &mut Context<Self>) {
        self.opened = None;
        cx.notify();
        let Some(line) = self.changes.get(index).map(|change| change.after.start) else { return };
        if self.is_saving || self.is_edited(cx) {
            self.diff_line = Some(line);
            self.save(cx);
            return;
        }
        self.open_diff(line, cx);
    }

    fn open_diff(&self, line: usize, cx: &mut Context<Self>) {
        let path: String = self.path.clone();
        self.model.update(cx, |model, cx| {
            // the status may not know about the last edits yet
            let change: FileChange = model.change_of(&path).cloned().unwrap_or_else(|| FileChange::new(path, ChangeKind::Modified));
            cx.emit(ModelEvent::OpenAt(Document::Diff { source: DiffSource::Worktree, change }, line));
        });
    }

    /// Place of the menu of a change: under its last line.
    fn place_of_menu(&self, cx: &App) -> Option<Point<Pixels>> {
        let change: &LineChange = self.changes.get(self.opened?)?;
        let state: &EditorState = self.state.read(cx);
        let mark: Bounds<Pixels> = mark_bounds(state, change, separator_left(state)? - MARK_INSET)?;
        let is_visible: bool = mark.bottom() > state.input_bounds().top() && mark.top() < state.input_bounds().bottom();
        is_visible.then(|| point(mark.left(), mark.bottom().min(state.input_bounds().bottom() - LINE_HEIGHT)))
    }

    /// Replaces the arrows of the editor. It goes before it, since the editor takes its style back whenever it is drawn.
    fn render_arrows(&self) -> impl IntoElement + use<> {
        let (state, is_file): (Entity<EditorState>, bool) = (self.state.clone(), self.role.is_file());
        let set_style = move |area: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let mouse: Point<Pixels> = window.mouse_position();
            let is_near: bool = area.contains(&mouse) && separator_left(state.read(cx)).is_some_and(|left| mouse.x < left);
            let mut style: InputEditorStyle = editor_style(is_near, cx);
            if !is_file {
                // over the colors of the changes
                style.editor_active_line = Some(rgba(SIDE_ACTIVE_LINE).into());
            }
            state.update(cx, |state, _| state.set_editor_style(style));
        };
        canvas(set_style, |_, (), _, _| ()).absolute().top_0().left_0().size_full()
    }

    fn render_marks(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editor: Entity<Self> = cx.entity();
        let drawn: Entity<Self> = editor.clone();
        canvas(
            move |_, window, cx| {
                let this: &Self = editor.read(cx);
                let state: &EditorState = this.state.read(cx);
                let hovered: Option<Bounds<Pixels>> = this
                    .hovered
                    .and_then(|index| mark_bounds(state, this.changes.get(index)?, separator_left(state)? - MARK_INSET));
                let place: Option<Point<Pixels>> = this.place_of_menu(cx);
                if place != this.menu_place {
                    let editor: Entity<Self> = editor.clone();
                    window.defer(cx, move |_, cx| {
                        editor.update(cx, |this, cx| {
                            this.menu_place = place;
                            cx.notify();
                        });
                    });
                }
                hovered.map(|bounds| window.insert_hitbox(bounds, HitboxBehavior::Normal))
            },
            move |whole, hitbox, window, cx| {
                if let Some(hitbox) = hitbox {
                    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                }
                let this: &Self = drawn.read(cx);
                let state: &EditorState = this.state.read(cx);
                let Some(left) = separator_left(state) else { return };
                let area: Bounds<Pixels> = state.input_bounds();
                if this.role.is_file() {
                    window.paint_quad(fill(Bounds::new(point(left, whole.top()), size(px(1.), whole.size.height)), rgb(GUIDE)));
                }
                this.paint_guides(state, left, window);
                for (index, change) in this.changes.iter().enumerate() {
                    let Some(bounds) = mark_bounds(state, change, left - MARK_INSET) else { continue };
                    let is_wide: bool = this.hovered == Some(index) || this.opened == Some(index);
                    paint_mark(change.kind(), bounds, is_wide, area, window);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// `separator` is the line on the left of the text, which goes on from top to bottom.
    fn paint_guides(&self, state: &EditorState, separator: Pixels, window: &mut Window) {
        let area: Bounds<Pixels> = state.input_bounds();
        let Some(origin) = state.text_origin_offset() else { return };
        let text_left: Pixels = area.left() + origin;
        let font: gpui::FontId = window.text_system().resolve_font(&gpui::font(MONO_FONT));
        let advance: Pixels = window.text_system().layout_width(font, FONT_SIZE, ' ');
        let left_of = |column: usize| (text_left + state.scroll_offset().x + advance * column as f32).round();
        let rows: Vec<(usize, Bounds<Pixels>)> = state
            .visible_row_range()
            .unwrap_or_default()
            .filter_map(|row| Some((row, state.row_bounds(row)?)))
            .collect();
        let mut paint = |rows: &[(usize, Bounds<Pixels>)], left: Pixels, color: Color| {
            let (Some((_, first)), Some((_, last))) = (rows.first(), rows.last()) else { return };
            let line: Bounds<Pixels> = Bounds::from_corners(point(left, first.top()), point(left + px(1.), last.bottom()));
            window.paint_quad(fill(line.intersect(&area), rgb(color)));
        };
        let on_screen = |guide: &Guide| {
            let start: usize = rows.partition_point(|(row, _)| *row < guide.rows.start);
            &rows[start..rows.partition_point(|(row, _)| *row < guide.rows.end).max(start)]
        };
        // the line on the left of the text already is the one of the first column
        for guide in self.lexer.borrow().outline.guides.iter().filter(|guide| guide.column > 0) {
            let left: Pixels = left_of(guide.column);
            if left >= text_left {
                paint(on_screen(guide), left, GUIDE);
            }
        }
        let Some(Pair { guide, .. }) = &self.pair else { return };
        if guide.column == 0 {
            paint(on_screen(guide), separator, GUIDE_ACTIVE);
            return;
        }
        let left: Pixels = left_of(guide.column);
        if left < text_left { return; }
        let tab: usize = self.lexer.borrow().tab;
        // some lines of a block start before it
        let is_free = |row: &(usize, Bounds<Pixels>)| {
            indentation(state.text().slice_line(row.0).chars(), tab).is_none_or(|column| column > guide.column)
        };
        on_screen(guide).chunk_by(|above, below| is_free(above) == is_free(below)).for_each(|rows| {
            if is_free(&rows[0]) {
                paint(rows, left, GUIDE_ACTIVE);
            }
        });
    }

    /// Menu of a change, as the IDEs of JetBrains have it: a bar, then the lines that were there.
    fn render_menu(&self, index: usize, place: Point<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let change: &LineChange = self.changes.get(index)?;
        let old: Vec<&str> = self.committed.as_ref()?.lines_of(change);
        let count: usize = self.changes.len();
        let bar: Div = div()
            .flex()
            .items_center()
            .p(px(3.))
            .gap(px(2.))
            .font_family(UI_FONT)
            .child(
                icon_button("mark-previous", "arrow-up", tr("Previous change"), index > 0).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if index > 0 {
                            this.open_change(index - 1, window, cx);
                        }
                    },
                )),
            )
            .child(
                icon_button("mark-next", "arrow-down", tr("Next change"), index + 1 < count).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if index + 1 < this.changes.len() {
                            this.open_change(index + 1, window, cx);
                        }
                    },
                )),
            )
            .child(separator())
            .child(
                icon_button("mark-rollback", "undo-2", tr("Roll back these lines"), true)
                    .on_click(cx.listener(move |this, _, window, cx| this.roll_back(index, window, cx))),
            )
            .child(
                icon_button("mark-diff", "diff-arrows", tr("Show diff"), true)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_diff(index, cx))),
            );
        let mut highlighter: Highlighter = Highlighter::new(Syntax::of(&self.path));
        let lines: Vec<Div> = old
            .iter()
            .take(200)
            .map(|line| {
                let spans: Spans = highlighter.line(line);
                div()
                    .h(LINE_HEIGHT)
                    .line_height(LINE_HEIGHT)
                    .whitespace_nowrap()
                    .child(StyledText::new(line.to_string()).with_highlights(spans))
            })
            .collect();
        let menu = div()
            .id("mark-menu")
            .occlude()
            .flex()
            .flex_col()
            .items_start()
            .max_w(px(720.))
            .rounded(CONTROL_RADIUS)
            .border_1()
            .border_color(rgb(CONTROL_BORDER))
            .bg(rgb(RAISED))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                // another mark opens its own menu
                if this.change_at(event.position, cx).is_none() {
                    this.opened = None;
                    cx.notify();
                }
            }))
            .child(bar)
            .when(!lines.is_empty(), |menu| {
                menu.child(
                    div()
                        .id("mark-lines")
                        .w_full()
                        .max_h(LINE_HEIGHT * 12.)
                        .overflow_scroll()
                        .px(px(10.))
                        .py(px(5.))
                        .border_t_1()
                        .border_color(rgb(CONTROL_BORDER))
                        .bg(rgb(ISLAND))
                        .rounded_b(CONTROL_RADIUS)
                        .font_family(MONO_FONT)
                        .text_size(FONT_SIZE)
                        .children(lines),
                )
            });
        let menu = anchored().position(place).snap_to_window_with_margin(px(8.)).child(menu);
        Some(deferred(menu).with_priority(1).into_any_element())
    }

    fn render_conflict(&self, cx: &mut Context<Self>) -> Div {
        strip(tr("Another application changed this file while you were editing it."))
            .child(button("keep-mine", tr("Keep mine")).primary().on_click(cx.listener(|this, _, _, cx| {
                this.set_conflicted(false, cx);
                this.write(true, cx);
            })))
            .child(button("take-theirs", tr("Discard mine")).outline().on_click(cx.listener(|this, _, _, cx| {
                this.takes_disk = true;
                cx.emit(FileEditorEvent::Reload);
            })))
    }
}

/// Line of text over a file, with room for buttons.
pub fn strip(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(TOOLBAR_HEIGHT)
        .px(px(12.))
        .gap(px(8.))
        .border_b_1()
        .border_color(rgb(BORDER))
        .bg(rgb(RAISED))
        .font_family(UI_FONT)
        .child(div().flex_1().min_w_0().truncate().child(message.into()))
}

fn top_row(state: &EditorState) -> usize {
    (-f32::from(state.scroll_offset().y) / f32::from(LINE_HEIGHT)).max(0.) as usize
}

fn write(disk: &Mutex<Disk>, path: &Path, format: Format, text: &Rope, save: usize, is_forced: bool) -> Result<Saved> {
    let mut disk = disk.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if disk.save > save { return Ok(Saved::Done(disk.known)); }
    let saved: Saved = format.save(path, &text.to_string(), (!is_forced).then_some(disk.known))?;
    if let Saved::Done(fingerprint) = saved {
        *disk = Disk { known: fingerprint, save };
    }
    Ok(saved)
}

/// Smallest edit that turns a text into another.
fn replacement(old: &str, new: &str) -> Option<(Range<usize>, String)> {
    if old == new { return None; }
    let same = |left: (char, char)| left.0 == left.1;
    let start: usize = old.chars().zip(new.chars()).take_while(|pair| same(*pair)).map(|(letter, _)| letter.len_utf8()).sum();
    let (old_rest, new_rest): (&str, &str) = (&old[start..], &new[start..]);
    let end: usize = old_rest
        .chars()
        .rev()
        .zip(new_rest.chars().rev())
        .take_while(|pair| same(*pair))
        .map(|(letter, _)| letter.len_utf8())
        .sum();
    Some((start..old.len() - end, new_rest[..new_rest.len() - end].to_owned()))
}

/// Colors of the IDEs of JetBrains.
fn color_of(kind: LineChangeKind) -> Color {
    match kind {
        LineChangeKind::Added => MARK_ADDED,
        LineChangeKind::Modified => MARK_MODIFIED,
        LineChangeKind::Deleted => MARK_DELETED,
    }
}

/// Style that the library gives to its editors, with our arrows. The ones of open blocks only show under the mouse.
fn editor_style(is_near: bool, cx: &App) -> InputEditorStyle {
    let theme: &gpui_component::Theme = cx.theme();
    let colors: &gpui_component::highlighter::HighlightThemeStyle = &theme.highlight_theme.style;
    InputEditorStyle {
        foreground: theme.foreground,
        muted_foreground: theme.muted_foreground,
        background: rgb(ISLAND).into(),
        border: theme.border,
        selection: theme.selection,
        caret: theme.caret,
        diagnostics: DiagnosticColors::default(),
        highlight_styles: theme.highlight_theme.clone(),
        editor_invisible: colors.editor_invisible,
        editor_active_line: colors.editor_active_line,
        editor_gutter_background: colors.editor_gutter_background,
        fold_icon_renderer: Some(Rc::new(move |index, is_folded| {
            let name: &str = if is_folded { "chevron-right" } else { "chevron-down" };
            div()
                .id(("fold-arrow", index))
                .group("fold-arrow")
                .size(px(14.))
                .cursor_pointer()
                .when(is_near || is_folded, |arrow| {
                    let glyph = icon(name, px(14.), rgb(TEXT_FAINT));
                    arrow.child(glyph.group_hover("fold-arrow", |style| style.text_color(rgb(TEXT))))
                })
                .into_any_element()
        })),
    }
}

/// What follows the first line of a folded block: dots, then the end of its last line.
fn render_folded(lexer: &Lexer, row: usize) -> AnyElement {
    let fold: Option<Fold> = lexer.outline.fold_at(row).copied();
    let last: Option<usize> = fold.map(|fold| fold.end).filter(|end| *end < lexer.text.lines_len());
    let tail: String = last
        .zip(fold.and_then(|fold| fold.tail))
        .and_then(|(end, (place, _))| Some(lexer.text.slice_line(end).to_string().get(place..)?.trim_end().to_owned()))
        .unwrap_or_default();
    let length: usize = fold.and_then(|fold| fold.tail).map_or(0, |(_, length)| length);
    let (closing, rest): (&str, &str) = tail.split_at_checked(length).unwrap_or(("", &tail));
    let mut spans: Spans = Highlighter::new(lexer.syntax).line(rest);
    // the last line can start another block, folded as well
    let next: Option<usize> = last.filter(|row| !rest.is_empty() && lexer.folded.binary_search(row).is_ok());
    if next.is_some_and(|row| lexer.outline.fold_at(row).is_some_and(|fold| fold.open.is_some())) && rest.is_ascii() {
        let folded: HighlightStyle = HighlightStyle { background_color: Some(rgb(FOLDED).into()), ..Default::default() };
        spans.push((rest.len() - 1..rest.len(), folded));
    }
    div()
        .flex()
        .h(LINE_HEIGHT)
        .line_height(LINE_HEIGHT)
        .font_family(MONO_FONT)
        .text_size(FONT_SIZE)
        .whitespace_nowrap()
        .when(fold.is_some_and(|fold| fold.open.is_none() && fold.tail.is_none_or(|(_, length)| length > 0)), |line| line.pl(px(4.)))
        .child(div().bg(rgb(FOLDED)).text_color(rgb(TEXT_DIM)).child(format!("...{closing}")))
        .when(!rest.is_empty(), |line| line.child(StyledText::new(rest.to_owned()).with_highlights(spans)))
        .children(next.map(|row| render_folded(lexer, row)))
        .into_any_element()
}

/// Place of the line between the gutter and the text.
fn separator_left(state: &EditorState) -> Option<Pixels> {
    Some((state.input_bounds().left() + state.text_origin_offset()? - TEXT_GAP).round())
}

/// Line that shows another one: itself, or the first of the folded block that hides it.
fn shown_row(state: &EditorState, mut row: usize) -> usize {
    let folds: &[FoldRange] = state.display_map().folded_ranges();
    while let Some(fold) = folds.iter().find(|fold| row > fold.start_line && row < fold.end_line) {
        row = fold.start_line;
    }
    row
}

/// Rectangle of a mark, as far as the lines are on screen. Deleted lines have none, so theirs is flat.
fn mark_bounds(state: &EditorState, change: &LineChange, left: Pixels) -> Option<Bounds<Pixels>> {
    let visible: Range<usize> = state.visible_row_range()?;
    let (start, end): (usize, usize) = (change.after.start, change.after.end);
    if start == end {
        let y: Pixels = match state.row_bounds(start) {
            Some(bounds) => bounds.top(),
            None => state.row_bounds(shown_row(state, start.checked_sub(1)?))?.bottom(),
        };
        return Some(Bounds::new(point(left, y), size(WIDE_MARK_WIDTH, px(0.))));
    }
    let (first, last): (usize, usize) = (shown_row(state, start), shown_row(state, end - 1));
    let (first, last): (usize, usize) = (first.max(visible.start), last.min(visible.end.saturating_sub(1)));
    if first > last { return None; }
    // lines between them can be folded
    let top: Pixels = (first..=last).find_map(|row| state.row_bounds(row))?.top();
    let bottom: Pixels = (first..=last).rev().find_map(|row| state.row_bounds(row))?.bottom();
    Some(Bounds::from_corners(point(left, top), point(left + WIDE_MARK_WIDTH, bottom)))
}

/// Mark of lines as high as `area`, for the help.
pub fn paint_mark_sample(kind: LineChangeKind, area: Bounds<Pixels>, window: &mut Window) {
    let mark: Bounds<Pixels> = match kind {
        LineChangeKind::Deleted => Bounds::new(point(area.left(), area.center().y), size(WIDE_MARK_WIDTH, px(0.))),
        _ => area,
    };
    paint_mark(kind, mark, false, area, window);
}

fn paint_mark(kind: LineChangeKind, bounds: Bounds<Pixels>, is_wide: bool, area: Bounds<Pixels>, window: &mut Window) {
    let color: gpui::Rgba = rgb(color_of(kind));
    if kind != LineChangeKind::Deleted {
        let width: Pixels = if is_wide { WIDE_MARK_WIDTH } else { MARK_WIDTH };
        let bar: Bounds<Pixels> = Bounds::new(bounds.origin, size(width, bounds.size.height)).intersect(&area);
        window.paint_quad(fill(bar, color).corner_radii(px(1.)));
        return;
    }
    let side: Pixels = if is_wide { TRIANGLE_SIDE + px(2.) } else { TRIANGLE_SIDE };
    let (left, y): (Pixels, Pixels) = (bounds.left(), bounds.top());
    if y + side < area.top() || y - side > area.bottom() { return; }
    let mut triangle: PathBuilder = PathBuilder::fill();
    // before the first line, only its lower half fits
    triangle.move_to(point(left, (y - side).max(area.top())));
    triangle.line_to(point(left + side, y));
    triangle.line_to(point(left, y + side));
    triangle.close();
    if let Ok(path) = triangle.build() {
        window.paint_path(path, color);
    }
}

impl Render for FileEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu: Option<AnyElement> = self
            .opened
            .zip(self.menu_place)
            .and_then(|(index, place)| self.render_menu(index, place, cx));
        let bars: Pixels = self.bars_height(cx);
        let is_editable: bool = self.role.refusal().is_none();
        let hint: Option<AnyElement> = self.hint.zip(self.role.refusal()).map(|(place, refusal)| render_hint(place, refusal));
        let state: Entity<EditorState> = self.state.clone();
        // an option already on stays there to be turned off
        let has_blame: bool = (self.role.is_file() || self.diff_blame.is_some())
            && self.model.read(cx).is_repository()
            && (self.is_blamed() || !is_simple(cx));
        let blamed: Entity<Self> = cx.entity();
        let numbers: GutterStyle = GutterStyle::default()
            .with_gap(if self.role.is_file() { TEXT_GAP } else { SIDE_GAP })
            .with_line_number_color(rgb(LINE_NUMBER).into())
            .with_active_line_number_color(rgb(TEXT_DIM).into());
        let editor: Editor = Editor::new(&self.state)
            .appearance(false)
            .bordered(false)
            .readonly(!is_editable)
            // no room above the first line, where the mouse would leave the gutter
            .xsmall()
            .gutter_style(numbers)
            .h(relative(1.))
            .font_family(MONO_FONT)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT);
        div()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_search_key))
            .children(self.finder.render(window, cx))
            .when(self.is_conflicted, |view| view.child(self.render_conflict(cx)))
            .children(self.reason().map(|reason| strip(tr(reason)).text_color(rgb(TEXT_DIM))))
            .when(self.room > bars, |view| view.child(div().flex_none().h(self.room - bars)))
            // the column goes last, drawn once the lines have their place
            .child(
                div().flex().when(!self.is_blame_after, |row| row.flex_row_reverse()).flex_1().min_h_0().child(
                div()
                    .id("file-editor")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        if event.button != MouseButton::Left { return; }
                        if let Some(index) = this.change_at(event.position, cx) {
                            this.open_change(index, window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| this.save(cx)))
                    .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                        let hovered: Option<usize> = this.change_at(event.position, cx);
                        if this.hovered != hovered {
                            this.hovered = hovered;
                            cx.notify();
                        }
                    }))
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.opened.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                        if this.opened.take().is_some() {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if Shortcut::Save.is_pressed(&event.keystroke, cx) {
                            this.save(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(self.render_arrows())
                    .child(editor)
                    .child(self.render_marks(cx))
                    .context_menu(move |menu: PopupMenu, _, cx| {
                        let has_selection: bool = !state.read(cx).selected_range().is_empty();
                        menu.action_context(state.focus_handle(cx))
                            .when(is_editable, |menu| {
                                menu.menu(tr("Undo"), Box::new(Undo))
                                    .menu(tr("Redo"), Box::new(Redo))
                                    .separator()
                                    .menu_with_enable(tr("Cut"), Box::new(Cut), has_selection)
                            })
                            .menu_with_enable(tr("Copy"), Box::new(Copy), has_selection)
                            .when(is_editable, |menu| menu.menu(tr("Paste"), Box::new(Paste)))
                            .separator()
                            .menu(tr("Select all"), Box::new(SelectAll))
                            .when(has_blame, |menu| {
                                let (is_on, refusal): (bool, Option<&'static str>) =
                                    (blamed.read(cx).is_blamed(), blamed.read(cx).blame_refusal());
                                let blamed: Entity<Self> = blamed.clone();
                                let entry: PopupMenuItem = PopupMenuItem::new(if is_on { tr("Hide blame") } else { tr("Show blame") })
                                    .on_choose(move |_, _, cx| blamed.update(cx, |this, cx| this.ask_blame(!is_on, cx)));
                                menu.separator().item(entry.unless(refusal))
                            })
                    }),
                )
                .children(self.blame.clone()),
            )
            .children(menu)
            .children(hint)
    }
}

impl Searchable for FileEditor {
    fn finder(&mut self) -> &mut Finder {
        &mut self.finder
    }

    fn selected_words(&self, cx: &App) -> Option<String> {
        let state: &EditorState = self.state.read(cx);
        let range: Range<usize> = state.selected_range();
        (!range.is_empty()).then(|| state.text().slice(range).to_string())
    }

    fn find(&mut self, criteria: &Criteria, is_new: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.set_search_regex(criteria.is_pattern, cx);
            state.set_search_whole_word(criteria.is_whole_word, cx);
            state.set_search_query(criteria.words.clone(), !criteria.has_case, cx);
        });
        if is_new {
            self.show_match(cx);
        }
    }

    fn go_to_next(&mut self, is_back: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| if is_back { state.previous_search_match(cx) } else { state.next_search_match(cx) });
    }

    fn found(&self, cx: &App) -> Found {
        Found::of(&self.state.read(cx).search_session().matcher)
    }

    /// The current match stays selected.
    fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let matcher: &SearchMatcher = &state.search_session().matcher;
            let found: Option<Range<usize>> =
                matcher.current().and_then(|index| matcher.matched_ranges().get(index).cloned());
            state.close_search(cx);
            if let Some(found) = found {
                let scroll: Point<Pixels> = state.scroll_offset();
                state.set_selected_range(found, cx);
                state.set_scroll_offset(scroll, cx);
            }
            state.focus(window, cx);
        });
    }

    fn can_replace(&self) -> bool {
        self.role.refusal().is_none()
    }

    fn replace(&mut self, replacement: &str, is_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !is_all {
            self.state.update(cx, |state, cx| state.replace_current_search_match(replacement, window, cx));
            return;
        }
        let count: usize = self.replace_all(replacement, window, cx);
        let message: String = counted(count, "1 match replaced", "{count} matches replaced");
        self.model.update(cx, |model, cx| model.notice(message, false, cx));
    }
}

/// Says why an edit was refused, under the cursor.
fn render_hint(place: Point<Pixels>, NotEditable(reason): NotEditable) -> AnyElement {
    let hint: Div = div()
        .px(px(10.))
        .py(px(5.))
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(rgb(CONTROL_BORDER))
        .bg(rgb(RAISED))
        .shadow_lg()
        .font_family(UI_FONT)
        .child(reason);
    deferred(anchored().position(place).snap_to_window_with_margin(px(8.)).child(hint)).with_priority(1).into_any_element()
}

/// Colors the lines on screen. Only block comments make a line depend on the ones above.
struct EditorHighlighter {
    lexer: Rc<RefCell<Lexer>>,
}

impl EditorHighlighter {
    /// Takes a text that is the same as before down to `row`.
    fn set_text(&self, text: &Rope, row: usize) {
        let mut lexer = self.lexer.borrow_mut();
        lexer.set_text(text, row);
        // larger ones are read in the background
        if text.len() <= SMALL_TEXT {
            lexer.outline = Outline::read(&text.to_string(), lexer.syntax, lexer.tab);
        }
    }
}

impl InputHighlighter for EditorHighlighter {
    fn language(&self) -> SharedString {
        SharedString::default()
    }

    fn update(&mut self, edit: Option<InputEdit>, text: &Rope, _: bool, _: &mut Window, _: &mut Context<EditorState>) {
        self.set_text(text, edit.map_or(0, |edit| edit.start_position.row));
    }

    fn update_batch(&mut self, edits: &[(InputEdit, Rope)], _: bool, _: &mut Window, _: &mut Context<EditorState>) {
        let Some((_, text)) = edits.last() else { return };
        self.set_text(text, edits.iter().map(|(edit, _)| edit.start_position.row).min().unwrap_or_default());
    }

    fn styles(&self, range: &Range<usize>, _: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut lexer = self.lexer.borrow_mut();
        let text: Rope = lexer.text.clone();
        let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut done: usize = range.start;
        let end: usize = range.end.min(text.len());
        let mut row: usize = text.offset_to_point(range.start.min(end)).row;
        while done < end && row < text.lines_len() {
            let start: usize = text.line_start_offset(row);
            let mut highlighter: Highlighter = lexer.highlighter_at(row);
            for (span, style) in highlighter.line(&text.slice_line(row).to_string()) {
                let span: Range<usize> = (start + span.start).max(done)..(start + span.end).min(end);
                if span.is_empty() { continue; }
                if span.start > done {
                    styles.push((done..span.start, HighlightStyle::default()));
                }
                done = span.end;
                styles.push((span, style));
            }
            row += 1;
            if text.line_start_offset(row) >= end { break; }
        }
        if done < range.end {
            styles.push((done..range.end, HighlightStyle::default()));
        }
        styles
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.lexer.borrow().outline.ranges()
    }

    fn fold_ranges_for_edit(&self, _: Range<usize>, text: &Rope) -> Vec<FoldRange> {
        // out of date until the background is done
        if text.len() > SMALL_TEXT { return Vec::new(); }
        self.fold_ranges(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_differs_is_replaced() {
        let texts: [(&str, &str); 7] =
            [("abc", "abc"), ("a\nb\nc", "a\nB\nc"), ("aa", "aaa"), ("", "new"), ("old", ""), ("é", "è"), ("aba", "ababa")];
        for (old, new) in texts {
            let mut text: String = old.into();
            if let Some((range, content)) = replacement(old, new) {
                text.replace_range(range, &content);
            }
            assert_eq!(text, new);
        }
        assert_eq!(replacement("one two three", "one 2 three"), Some((4..7, "2".into())));
    }

    #[test]
    fn colors_cover_the_whole_range_in_order() {
        struct NoStyle;
        impl HighlightStyleResolver for NoStyle {
            fn style(&self, _: &str) -> Option<HighlightStyle> {
                None
            }
        }
        let text: &str = "let a = 1;\n/* open\nstill let\n*/ let b = \"é\";\n\n";
        let lexer: Rc<RefCell<Lexer>> = Rc::new(RefCell::new(Lexer::new(Syntax::CLike, 4)));
        lexer.borrow_mut().set_text(&Rope::from(text), 0);
        let highlighter: EditorHighlighter = EditorHighlighter { lexer };
        for start in (0..text.len()).filter(|start| text.is_char_boundary(*start)) {
            let styles: Vec<(Range<usize>, HighlightStyle)> = highlighter.styles(&(start..text.len()), &NoStyle);
            assert_eq!((styles[0].0.start, styles[styles.len() - 1].0.end), (start, text.len()));
            assert!(styles.windows(2).all(|pair| pair[0].0.end == pair[1].0.start));
        }
        let inside: Range<usize> = 19..28;
        assert_eq!(&text[inside.clone()], "still let");
        assert_eq!(highlighter.styles(&inside, &NoStyle).len(), 1);
    }
}
