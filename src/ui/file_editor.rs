//! Edits a file of the working tree, saved by itself. Bars beside the line numbers show what changed since the last commit.

use super::diff_lines::LINE_HEIGHT;
use super::diff_panel::END_GAP_ROWS;
use super::highlight::{Highlighter, Spans, Syntax};
use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{button, icon_button, separator};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Div, Entity, EventEmitter, Focusable as _, HighlightStyle,
    HitboxBehavior, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, PathBuilder, Pixels,
    Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, Window, anchored,
    canvas, deferred, div, fill, point, prelude::FluentBuilder as _, px, relative, rgb, size,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{
    Copy, Cut, Editor, EditorState, Escape, FoldRange, GutterColumn, GutterStyle, HighlightStyleResolver, InputEdit, InputEvent,
    InputHighlighter, InputHighlighterFactory, InputHit, InputHitArea, OverviewRulerDecoration,
    OverviewRulerDecorationCollection, Paste, Redo, Rope, RopeExt as _, SelectAll, TabSize, Undo,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use mx_git_viewer::filesystem::text::{self, Fingerprint, Format, Saved, TextFile};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::line_changes::{Committed, LineChange, LineChangeKind};
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Pause in the typing after which the file is saved.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// Larger texts are compared in the background.
const SMALL_TEXT: usize = 128 * 1024;
/// Bar of the search, drawn by the editor.
const SEARCH_HEIGHT: Pixels = px(32.);
/// Room for the marks, which grow under the mouse.
const STRIP_WIDTH: Pixels = px(16.);
/// Between a line number and its mark.
const MARK_GAP: Pixels = px(5.);
const MARK_WIDTH: Pixels = px(4.);
const WIDE_MARK_WIDTH: Pixels = px(8.);
/// Half of the height of the triangle that stands for deleted lines.
const TRIANGLE_SIDE: Pixels = px(5.);

pub enum FileEditorEvent {
    Edited,
    Scrolled,
    /// Bars over the text came or went.
    Arranged,
    /// The content of the disk is needed.
    Reload,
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
    ruler: OverviewRulerDecorationCollection,
    /// Change under the mouse.
    hovered: Option<usize>,
    /// Change whose menu is open, and where it is once the text is laid out.
    opened: Option<usize>,
    menu_place: Option<Point<Pixels>>,
    top_row: usize,
    is_searching: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FileEditorEvent> for FileEditor {}

fn highlighter_factory(path: &str) -> InputHighlighterFactory {
    let syntax: Syntax = Syntax::of(path);
    Rc::new(move |_| Some(Box::new(EditorHighlighter::new(syntax))))
}

impl FileEditor {
    pub fn new(
        model: Entity<RepoModel>,
        path: String,
        file: TextFile,
        committed: Option<Arc<Committed>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let indentation: Option<usize> = text::indentation(&file.text);
        let factory: InputHighlighterFactory = highlighter_factory(&path);
        let state: Entity<EditorState> = cx.new(|cx| {
            let mut state: EditorState = EditorState::new(window, cx)
                .soft_wrap(false)
                .folding(false)
                .auto_close(false)
                .smart_indent(false)
                .indent_guides(false)
                .active_line_only_when_focused(true)
                .scroll_beyond_last_line(Some(END_GAP_ROWS))
                .gutter_order([GutterColumn::Decorations, GutterColumn::LineNumbers])
                .gutter_decorations_width(STRIP_WIDTH)
                .tab_size(TabSize { tab_size: indentation.unwrap_or(4), hard_tabs: indentation.is_none() })
                .default_value(file.text);
            state.set_highlighter_factory(factory, cx);
            state.set_context_menu_enabled(false);
            // stays empty: it only keeps the room of the marks, drawn here for their shapes
            state.create_gutter_decorations_collection(Vec::new(), cx);
            state
        });
        let ruler: OverviewRulerDecorationCollection =
            state.update(cx, |state, cx| state.create_overview_ruler_decorations_collection(Vec::new(), cx));
        let subscriptions: Vec<Subscription> = vec![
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
                let is_searching: bool = state.read(cx).search_session().is_active();
                if this.is_searching != is_searching {
                    this.is_searching = is_searching;
                    cx.emit(FileEditorEvent::Arranged);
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
        let disk_text: Rope = state.read(cx).text().clone();
        let mut editor: Self = Self {
            model,
            path,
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
            ruler,
            hovered: None,
            opened: None,
            menu_place: None,
            top_row: 0,
            is_searching: false,
            _subscriptions: subscriptions,
        };
        editor.compare(cx);
        editor
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    /// Place in the text of the first line on screen.
    pub fn top_offset(&self, cx: &App) -> usize {
        let text: &Rope = self.state.read(cx).text();
        text.line_start_offset(self.top_row.min(text.lines_len().saturating_sub(1)))
    }

    /// Puts the cursor at the start of a line.
    pub fn focus_line(&self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let position: usize = state.text().line_start_offset(line.min(state.text().lines_len().saturating_sub(1)));
            state.set_selected_range(position..position, cx);
            state.focus(window, cx);
        });
    }

    /// Room that bars take over the text.
    pub fn bars_height(&self) -> Pixels {
        let conflict: Pixels = if self.is_conflicted { TOOLBAR_HEIGHT } else { px(0.) };
        conflict + if self.is_searching { SEARCH_HEIGHT } else { px(0.) }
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
        let factory: InputHighlighterFactory = highlighter_factory(&path);
        self.state.update(cx, |state, cx| state.set_highlighter_factory(factory, cx));
        self.path = path;
    }

    fn is_edited(&self, cx: &App) -> bool {
        *self.state.read(cx).text() != self.disk_text
    }

    fn set_conflicted(&mut self, is_conflicted: bool, cx: &mut Context<Self>) {
        if self.is_conflicted == is_conflicted { return; }
        self.is_conflicted = is_conflicted;
        cx.emit(FileEditorEvent::Arranged);
        cx.notify();
    }

    fn on_edit(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        self.compare(cx);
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
        self.is_saving = true;
        self.saves += 1;
        let text: Rope = self.state.read(cx).text().clone();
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
                        this.disk_text = text;
                        if this.is_edited(cx) {
                            this.save_later(cx);
                        } else if let Some(line) = this.diff_line.take() {
                            this.open_diff(line, cx);
                        }
                    }
                    Ok(Saved::Changed) => this.set_conflicted(true, cx),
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
        let text: Rope = self.state.read(cx).text().clone();
        let path: PathBuf = self.model.read(cx).workdir.join(&self.path);
        let is_saved: bool =
            matches!(write(&self.disk, &path, self.format, &text, self.saves, false), Ok(Saved::Done(_)));
        if is_saved {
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
        if let Some(edit) = replacement(&old, &file.text) {
            self.state.update(cx, |state, cx| {
                let scroll: Point<Pixels> = state.scroll_offset();
                state.replace_ranges([edit], window, cx);
                state.set_scroll_offset(scroll, cx);
            });
        }
        cx.notify();
        true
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
        self.hovered = None;
        self.opened = None;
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

    /// Change whose mark is at a place of the window.
    fn change_at(&self, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let state: &EditorState = self.state.read(cx);
        let hit: InputHit = state.hit_test(position)?;
        if !matches!(hit.area, InputHitArea::Gutter { column: Some(GutterColumn::Decorations), .. }) { return None; }
        let row: usize = hit.row?;
        let is_low: bool = state.row_bounds(row).is_some_and(|bounds| position.y >= bounds.center().y);
        let is_there = |change: &LineChange| match change.kind() {
            // between two lines
            LineChangeKind::Deleted => change.after.start == row + usize::from(is_low),
            _ => change.after.contains(&row),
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
            let visible: Range<usize> = state.visible_row_range().unwrap_or_default();
            // the menu needs room under the change
            let margin: usize = 8;
            let is_visible: bool =
                change.after.start >= visible.start && change.after.end.max(change.after.start) + margin <= visible.end;
            let scroll: Point<Pixels> = state.scroll_offset();
            let position: usize = state.text().line_start_offset(change.after.start.min(state.text().lines_len().saturating_sub(1)));
            state.set_selected_range(position..position, cx);
            if is_visible {
                state.set_scroll_offset(scroll, cx);
                return;
            }
            let half: Pixels = state.input_bounds().size.height / 3.;
            let top: Pixels = (LINE_HEIGHT * change.after.start as f32 - half).max(px(0.));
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
            let change: FileChange = model.change_of(&path).cloned().unwrap_or(FileChange {
                path,
                old_path: None,
                kind: ChangeKind::Modified,
            });
            cx.emit(ModelEvent::OpenAt(Document::Diff { source: DiffSource::Worktree, change }, line));
        });
    }

    /// Place of the menu of a change: under its last line.
    fn place_of_menu(&self, cx: &App) -> Option<Point<Pixels>> {
        let change: &LineChange = self.changes.get(self.opened?)?;
        let state: &EditorState = self.state.read(cx);
        let mark: Bounds<Pixels> = mark_bounds(state, change, strip_left(state)?)?;
        let is_visible: bool = mark.bottom() > state.input_bounds().top() && mark.top() < state.input_bounds().bottom();
        is_visible.then(|| point(mark.left(), mark.bottom().min(state.input_bounds().bottom() - LINE_HEIGHT)))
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
                    .and_then(|index| mark_bounds(state, this.changes.get(index)?, strip_left(state)?));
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
            move |_, hitbox, window, cx| {
                if let Some(hitbox) = hitbox {
                    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                }
                let this: &Self = drawn.read(cx);
                let state: &EditorState = this.state.read(cx);
                let Some(left) = strip_left(state) else { return };
                let area: Bounds<Pixels> = state.input_bounds();
                for (index, change) in this.changes.iter().enumerate() {
                    let Some(bounds) = mark_bounds(state, change, left) else { continue };
                    let is_wide: bool = this.hovered == Some(index) || this.opened == Some(index);
                    paint_mark(change.kind(), bounds, is_wide, area, window);
                }
            },
        )
        .absolute()
        .size_full()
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
                icon_button("mark-previous", "arrow-up", "Previous change", index > 0).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if index > 0 {
                            this.open_change(index - 1, window, cx);
                        }
                    },
                )),
            )
            .child(
                icon_button("mark-next", "arrow-down", "Next change", index + 1 < count).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if index + 1 < this.changes.len() {
                            this.open_change(index + 1, window, cx);
                        }
                    },
                )),
            )
            .child(separator())
            .child(
                icon_button("mark-rollback", "undo-2", "Roll back these lines", true)
                    .on_click(cx.listener(move |this, _, window, cx| this.roll_back(index, window, cx))),
            )
            .child(
                icon_button("mark-diff", "diff-arrows", "Show diff", true)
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
        strip("Another application changed this file while you were editing it.")
            .child(button("keep-mine", "Keep mine").primary().on_click(cx.listener(|this, _, _, cx| {
                this.set_conflicted(false, cx);
                this.write(true, cx);
            })))
            .child(button("take-theirs", "Discard mine").outline().on_click(cx.listener(|this, _, _, cx| {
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
fn color_of(kind: LineChangeKind) -> u32 {
    match kind {
        LineChangeKind::Added => 0x549159,
        LineChangeKind::Modified => 0x4a78c8,
        LineChangeKind::Deleted => 0x868a91,
    }
}

/// Left side of the room of the marks, which the editor only tells by what is under a point.
fn strip_left(state: &EditorState) -> Option<Pixels> {
    let area: Bounds<Pixels> = state.input_bounds();
    let width: usize = f32::from(state.text_origin_offset()?).max(0.).ceil() as usize;
    let start: Option<Pixels> = (0..width).map(|offset| area.left() + px(offset as f32 + 0.5)).find(|&x| {
        let hit: Option<InputHit> = state.hit_test(point(x, area.center().y));
        hit.is_some_and(|hit| matches!(hit.area, InputHitArea::Gutter { column: Some(GutterColumn::Decorations), .. }))
    });
    Some(start?.floor() + MARK_GAP)
}

/// Rectangle of a mark, as far as the lines are on screen. Deleted lines have none, so theirs is flat.
fn mark_bounds(state: &EditorState, change: &LineChange, left: Pixels) -> Option<Bounds<Pixels>> {
    let visible: Range<usize> = state.visible_row_range()?;
    let (start, end): (usize, usize) = (change.after.start, change.after.end);
    if start == end {
        let y: Pixels = match state.row_bounds(start) {
            Some(bounds) => bounds.top(),
            None => state.row_bounds(start.checked_sub(1)?)?.bottom(),
        };
        return Some(Bounds::new(point(left, y), size(WIDE_MARK_WIDTH, px(0.))));
    }
    let (first, last): (usize, usize) = (start.max(visible.start), (end - 1).min(visible.end.saturating_sub(1)));
    if first > last { return None; }
    let (top, bottom): (Pixels, Pixels) = (state.row_bounds(first)?.top(), state.row_bounds(last)?.bottom());
    Some(Bounds::from_corners(point(left, top), point(left + WIDE_MARK_WIDTH, bottom)))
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu: Option<AnyElement> = self
            .opened
            .zip(self.menu_place)
            .and_then(|(index, place)| self.render_menu(index, place, cx));
        let state: Entity<EditorState> = self.state.clone();
        let numbers: GutterStyle = GutterStyle::default()
            .with_gap(px(4.))
            .with_line_number_color(rgb(0x5a5d63).into())
            .with_active_line_number_color(rgb(TEXT_DIM).into());
        let editor: Editor = Editor::new(&self.state)
            .appearance(false)
            .bordered(false)
            .gutter_style(numbers)
            .h(relative(1.))
            .font_family(MONO_FONT)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT);
        div()
            .flex()
            .flex_col()
            .size_full()
            .when(self.is_conflicted, |view| view.child(self.render_conflict(cx)))
            .child(
                div()
                    .id("file-editor")
                    .relative()
                    .flex_1()
                    .min_h_0()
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
                        if event.keystroke.key == "s" && event.keystroke.modifiers.secondary(cx) {
                            this.save(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(editor)
                    .child(self.render_marks(cx))
                    .context_menu(move |menu: PopupMenu, _, cx| {
                        let has_selection: bool = !state.read(cx).selected_range().is_empty();
                        menu.action_context(state.focus_handle(cx))
                            .menu("Undo", Box::new(Undo))
                            .menu("Redo", Box::new(Redo))
                            .separator()
                            .menu_with_enable("Cut", Box::new(Cut), has_selection)
                            .menu_with_enable("Copy", Box::new(Copy), has_selection)
                            .menu("Paste", Box::new(Paste))
                            .separator()
                            .menu("Select all", Box::new(SelectAll))
                    }),
            )
            .children(menu)
    }
}

/// Colors the lines on screen. Only block comments make a line depend on the ones above.
struct EditorHighlighter {
    syntax: Syntax,
    text: Rope,
    /// Whether each line starts inside of a comment, as far as it was needed.
    starts: RefCell<Vec<bool>>,
}

impl EditorHighlighter {
    fn new(syntax: Syntax) -> Self {
        Self { syntax, text: Rope::new(), starts: RefCell::new(vec![false]) }
    }

    fn starts_in_comment(&self, row: usize) -> bool {
        if !self.syntax.has_blocks() { return false; }
        let mut starts = self.starts.borrow_mut();
        while starts.len() <= row {
            let above: usize = starts.len() - 1;
            let mut highlighter: Highlighter = Highlighter::resume(self.syntax, starts[above]);
            highlighter.line(&self.text.slice_line(above).to_string());
            starts.push(highlighter.is_in_block());
        }
        starts[row]
    }
}

impl InputHighlighter for EditorHighlighter {
    fn language(&self) -> SharedString {
        SharedString::default()
    }

    fn update(&mut self, edit: Option<InputEdit>, text: &Rope, _: bool, _: &mut Window, _: &mut Context<EditorState>) {
        self.text = text.clone();
        self.starts.borrow_mut().truncate(edit.map_or(1, |edit| edit.start_position.row + 1).max(1));
    }

    fn styles(&self, range: &Range<usize>, _: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut done: usize = range.start;
        let end: usize = range.end.min(self.text.len());
        let mut row: usize = self.text.offset_to_point(range.start.min(end)).row;
        while done < end && row < self.text.lines_len() {
            let start: usize = self.text.line_start_offset(row);
            let mut highlighter: Highlighter = Highlighter::resume(self.syntax, self.starts_in_comment(row));
            for (span, style) in highlighter.line(&self.text.slice_line(row).to_string()) {
                let span: Range<usize> = (start + span.start).max(done)..(start + span.end).min(end);
                if span.is_empty() { continue; }
                if span.start > done {
                    styles.push((done..span.start, HighlightStyle::default()));
                }
                done = span.end;
                styles.push((span, style));
            }
            row += 1;
            if self.text.line_start_offset(row) >= end { break; }
        }
        if done < range.end {
            styles.push((done..range.end, HighlightStyle::default()));
        }
        styles
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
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
        let mut highlighter: EditorHighlighter = EditorHighlighter::new(Syntax::CLike);
        highlighter.text = Rope::from(text);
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
