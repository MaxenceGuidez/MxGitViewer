//! Both versions of a file side by side, in two editors kept level by blank rows. The file of the working tree is edited
//! there, committed versions are only displayed. Between them, boxes pick what goes into the commit.

use super::file_editor::{FileEditor, FileEditorEvent, NOT_COMMITTED, Role, SMALL_TEXT};
use super::inclusion::Inclusion;
use super::layout::{SharedLayout, appearance, is_simple, update_appearance};
use super::model::RepoModel;
use super::theme::*;
use super::widgets::{empty_state, icon_button, labelled_checkbox, separator, toggle_button, toolbar};
use crate::memory;
use anyhow::{Result, bail};
use gpui::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, ClickEvent, ContentMask, Context, Div, Entity, EventEmitter,
    Focusable as _, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TransformationMatrix, Window, canvas, div,
    fill, point, prelude::FluentBuilder as _, px, quad, size, transparent_black,
};
use gpui_component::input::{
    EditorState, InputEvent, LineDecoration, LineDecorationProvider, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle, Rope, RopeExt as _, Spacer, SpacerProvider,
};
use mx_git_viewer::filesystem::text::{self, NotEditable, TextFile};
use mx_git_viewer::git::blame::Target;
use mx_git_viewer::git::contents::{self, Version};
use mx_git_viewer::git::diff::{self, DiffRow, DiffSource, FileDiff, RowKey, RowKind};
use mx_git_viewer::git::line_changes::LineChange;
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::git::submodules;
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

/// Kept free at the end of the bar, under the choice of the view.
const SELECTOR_ROOM: Pixels = px(96.);
const BOXES_WIDTH: Pixels = px(46.);
/// Left and size of the box of a block, then of the one of a line, in the middle column.
const BLOCK_BOX: (Pixels, Pixels) = (px(7.), px(15.));
const LINE_BOX: (Pixels, Pixels) = (px(27.), px(13.));
/// Opacity of the rows left out of the commit.
const LEFT_OUT_OPACITY: f32 = 0.5;
/// Rows over a change that the panel goes to before it was drawn.
const ROWS_ABOVE: usize = 8;

/// Same as the one of the editors, which only draw it while they have the focus.
const CARET_WIDTH: Pixels = px(1.);
const CARET_HEIGHT: f32 = 0.85;

const COMMITTED: NotEditable = NotEditable(later("This view is read-only"));

/// A diff and the texts of its sides, the one before first. A new or deleted file only has one.
pub struct Versions {
    diff: FileDiff,
    sides: [Option<(TextFile, Role)>; 2],
}

impl Versions {
    /// Fails with the reason when there is no text to compare.
    pub fn read(workdir: &Path, source: &DiffSource, change: &FileChange, has_head: bool) -> Result<Result<Self, &'static str>> {
        if change.is_repository() { return Ok(Err(tr("This folder is another repository, with its own history"))); }
        let diff: FileDiff = diff::read(workdir, source, change, has_head)?;
        if change.submodule.is_some() { return Self::of_submodule(workdir, change, diff); }
        if let Some(notice) = diff.notice.filter(|notice| [diff::BINARY, diff::TOO_LARGE].contains(notice)) {
            return Ok(Err(notice));
        }
        let shown = |text: String| (TextFile::shown(text), Role::Side(Some(COMMITTED)));
        if *source != DiffSource::Worktree {
            if let Some(notice) = diff.notice { return Self::without_changes(workdir, source, change, notice); }
            return Ok(Ok(Self { sides: [diff.side(0).map(shown), diff.side(1).map(shown)], diff }));
        }
        let is_new: bool = matches!(change.kind, ChangeKind::Added | ChangeKind::Untracked);
        let after: Option<(TextFile, Role)> = match std::fs::read(workdir.join(&change.path)) {
            // Git can stop following a file that stays there
            Ok(_) if change.kind == ChangeKind::Deleted => None,
            Ok(content) => {
                if let Some(notice) = diff::notice_of(&content).filter(|_| text::parse(&content).is_err()) { return Ok(Err(notice)); }
                Some(match text::parse(&content) {
                    Ok(file) => (file, Role::Side(None)),
                    Err(reason) => (TextFile::show(&content), Role::Side(Some(reason))),
                })
            }
            Err(_) => None,
        };
        let Some((file, _)) = &after else {
            if diff.rows.is_empty() { bail!(later("This file is not there anymore")); }
            return Ok(Ok(Self { sides: [diff.side(0).map(shown), None], diff }));
        };
        if diff.notice.is_none() && diff.leads_to(&file.text) {
            return Ok(Ok(Self { sides: [diff.side(0).map(shown), after], diff }));
        }
        // identical, edited meanwhile, or not what git compares
        let before: Option<String> = match diff.notice {
            Some(_) if is_new => None,
            Some(_) => Some(file.text.clone()),
            None => committed(workdir, source, change)?,
        };
        let diff: FileDiff = diff::between(before.as_deref().unwrap_or_default(), &file.text);
        Ok(Ok(Self { sides: [before.map(shown), after], diff }))
    }

    /// Commits that a submodule leaves and goes to, in place of the hash of each one.
    fn of_submodule(workdir: &Path, change: &FileChange, diff: FileDiff) -> Result<Result<Self, &'static str>> {
        if change.submodule.is_some_and(|submodule| !submodule.is_moved) && change.kind == ChangeKind::Modified {
            return Ok(Err(tr("Some files of this submodule changed. Open it to see them, and to commit them there")));
        }
        let ends: [Option<String>; 2] = [diff.side(0), diff.side(1)];
        let [before, after]: [Option<&str>; 2] = ends.each_ref().map(Option::as_deref);
        let sides: [Option<String>; 2] = submodules::commits(&workdir.join(&change.path), before, after).unwrap_or(ends);
        let [before, after]: [&str; 2] = sides.each_ref().map(|side| side.as_deref().unwrap_or_default());
        let diff: FileDiff = diff::between(before, after);
        Ok(Ok(Self { sides: sides.map(|side| side.map(|side| (TextFile::shown(side), Role::Side(Some(COMMITTED))))), diff }))
    }

    /// Sides of a change of a commit that git shows no line of, unless they are not texts.
    fn without_changes(
        workdir: &Path,
        source: &DiffSource,
        change: &FileChange,
        notice: &'static str,
    ) -> Result<Result<Self, &'static str>> {
        let mut texts: [Option<String>; 2] = [None, None];
        for (text, version) in texts.iter_mut().zip(contents::versions(workdir, source, change)?) {
            let Some(version) = version else { continue };
            let content: Vec<u8> = version.read(workdir)?;
            if diff::notice_of(&content).is_some() { return Ok(Err(notice)); }
            *text = Some(text_of(&content));
        }
        let [before, after]: [&str; 2] = texts.each_ref().map(|text| text.as_deref().unwrap_or_default());
        let diff: FileDiff = diff::between(before, after);
        Ok(Ok(Self { sides: texts.map(|text| text.map(|text| (TextFile::shown(text), Role::Side(Some(COMMITTED))))), diff }))
    }
}

fn text_of(content: &[u8]) -> String {
    text::parse(content).map_or_else(|_| TextFile::show(content).text, |file| file.text)
}

fn committed(workdir: &Path, source: &DiffSource, change: &FileChange) -> Result<Option<String>> {
    let [before, _]: [Option<Version>; 2] = contents::versions(workdir, source, change)?;
    let content: Option<Vec<u8>> = before.map(|version| version.read(workdir)).transpose()?;
    Ok(content.map(|content| text_of(&content)))
}

/// Blank rows beside a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Blank {
    line: usize,
    rows: usize,
    is_above: bool,
    /// They face lines of the other side.
    is_colored: bool,
}

/// Changes around a line, counted from zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Around {
    previous: Option<usize>,
    /// The one that the line belongs to.
    current: Option<usize>,
    next: Option<usize>,
}

/// Diff on screen, shared with the editors that show it.
#[derive(Default)]
struct Shown {
    diff: FileDiff,
    /// Changed rows, in order.
    keys: Vec<RowKey>,
    /// Row of every line, on each side.
    rows: [Vec<u32>; 2],
    blanks: [Vec<Blank>; 2],
    /// How many lines each editor shows, the empty one at the end too.
    lines: [usize; 2],
    /// File whose rows can be left out of the commit.
    path: Option<String>,
}

impl Shown {
    /// `lines` counts the lines that each editor shows, the empty one at the end too.
    fn new(diff: FileDiff, lines: [usize; 2]) -> Self {
        let rows: [Vec<u32>; 2] = [0, 1].map(|side| {
            let with_line = diff.rows.iter().enumerate().filter(|(_, row)| row.side(side).is_some());
            with_line.map(|(index, _)| index as u32).collect()
        });
        let blanks: [Vec<Blank>; 2] = [0, 1].map(|side| {
            let mut blanks: Vec<Blank> = blanks_of(&rows[side], diff.rows.len(), lines[side]);
            let last = |side: usize| lines[side].saturating_sub(rows[side].len());
            let missing: usize = last(1 - side).saturating_sub(last(side));
            if missing > 0 && lines[side] > 0 {
                blanks.push(Blank { line: lines[side] - 1, rows: missing, is_above: false, is_colored: false });
            }
            blanks
        });
        let keys: Vec<RowKey> = diff.rows.iter().filter_map(|row| row.key).collect();
        Self { diff, keys, rows, blanks, lines, path: None }
    }

    /// Lines of a block on a side. Without any there, it is at the line after the blank rows.
    fn lines_of(&self, block: &Range<usize>, side: usize) -> Range<usize> {
        let first = |row: usize| self.rows[side].partition_point(|&other| (other as usize) < row);
        let lines: Range<usize> = first(block.start)..first(block.end);
        if !lines.is_empty() { return lines; }
        let line: usize = lines.start.min(self.lines[side].saturating_sub(1));
        line..line + 1
    }

    fn around(&self, side: usize, line: usize) -> Around {
        let blocks: &[Range<usize>] = &self.diff.blocks;
        let before: usize = blocks.partition_point(|block| self.lines_of(block, side).end <= line);
        let until: usize = blocks.partition_point(|block| self.lines_of(block, side).start <= line);
        Around {
            previous: before.checked_sub(1),
            current: (before < until).then_some(before),
            next: (until < blocks.len()).then_some(until),
        }
    }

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

/// Rows without any line, among `count`. `rows` are the ones of the lines, which are fewer than the editor shows when
/// the text ends with an empty one.
fn blanks_of(rows: &[u32], count: usize, lines: usize) -> Vec<Blank> {
    let mut blanks: Vec<Blank> = Vec::new();
    let mut expected: usize = 0;
    let ends = rows.iter().map(|row| *row as usize).chain([count]);
    for (line, row) in ends.enumerate() {
        if row > expected {
            let is_above: bool = line < lines;
            let line: usize = if is_above { line } else { line.saturating_sub(1) };
            blanks.push(Blank { line, rows: row - expected, is_above, is_colored: true });
        }
        expected = row + 1;
    }
    blanks
}

/// Keeps a side level with the other, and colors its lines.
struct Side {
    shown: Rc<RefCell<Shown>>,
    index: usize,
    model: Entity<RepoModel>,
}

impl SpacerProvider for Side {
    fn spacers(&self, lines: Range<usize>, _: &App) -> Vec<Spacer> {
        let shown = self.shown.borrow();
        let blanks = shown.blanks[self.index].iter().filter(|blank| lines.contains(&blank.line));
        blanks
            .map(|blank| {
                let spacer: Spacer =
                    if blank.is_above { Spacer::above(blank.line, blank.rows) } else { Spacer::below(blank.line, blank.rows) };
                if blank.is_colored { spacer.with_background(rgb(DIFF_EMPTY).into()) } else { spacer }
            })
            .collect()
    }
}

impl LineDecorationProvider for Side {
    fn line_decorations(&self, lines: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let shown = self.shown.borrow();
        let is_picked: bool = shown.diff.is_divisible && !is_simple(cx);
        let inclusion: Option<&Inclusion> =
            shown.path.as_ref().filter(|_| is_picked).map(|path| self.model.read(cx).inclusion(path));
        lines
            .filter_map(|line| {
                let row: &DiffRow = shown.diff.rows.get(*shown.rows[self.index].get(line)? as usize)?;
                Some(LineDecoration::new(line).with_background(color_of(row, inclusion)?))
            })
            .collect()
    }
}

/// Behind the lines of a row, paler when it is left out of the commit.
fn color_of(row: &DiffRow, inclusion: Option<&Inclusion>) -> Option<Hsla> {
    let color: Hsla = rgb(match row.kind {
        RowKind::Context => return None,
        RowKind::Changed => DIFF_CHANGED,
        RowKind::Added => DIFF_ADDED,
        RowKind::Removed => DIFF_REMOVED,
    })
    .into();
    let is_left_out: bool = inclusion.zip(row.key.as_ref()).is_some_and(|(inclusion, key)| !inclusion.contains(key));
    Some(if is_left_out { color.opacity(LEFT_OUT_OPACITY) } else { color })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockBox {
    is_any: bool,
    is_all: bool,
}

/// Box of the middle column, to pick what goes into the commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoxKind {
    /// On the first row of a block of several.
    Block,
    Line,
}

impl BoxKind {
    /// `row` is the room of the row in the column.
    fn bounds(self, row: Bounds<Pixels>) -> Bounds<Pixels> {
        let (left, side): (Pixels, Pixels) = match self {
            Self::Block => BLOCK_BOX,
            Self::Line => LINE_BOX,
        };
        Bounds::new(row.origin + point(left, (LINE_HEIGHT - side) / 2.), size(side, side))
    }

    /// Same look as `widgets::checkbox`.
    fn paint(self, row: Bounds<Pixels>, is_checked: bool, is_partial: bool, window: &mut Window, cx: &App) {
        let bounds: Bounds<Pixels> = self.bounds(row);
        let (border, background): (Color, Color) = if is_checked { (ACCENT, ACCENT) } else { (CHECK_BORDER, RAISED) };
        window.paint_quad(fill(bounds, rgb(background)).corner_radii(px(3.)));
        window.paint_quad(quad(bounds, px(3.), transparent_black(), px(1.), rgb(border), BorderStyle::Solid));
        if !is_checked { return; }
        let glyph: &str = if is_partial { "icons/minus.svg" } else { "icons/check.svg" };
        let mark: Bounds<Pixels> = Bounds::centered_at(bounds.center(), size(px(11.), px(11.)));
        let color: Hsla = rgb(ON_ACCENT).into();
        let _ = window.paint_svg(mark, SharedString::new_static(glyph), None, TransformationMatrix::unit(), color, cx);
    }
}

pub enum DiffViewEvent {
    /// The content of the disk is needed.
    Reload,
    /// The blame came, went, or was read.
    Blame,
}

/// Editor of a side, with what the diff adds to it.
struct Pane {
    editor: Entity<FileEditor>,
    state: Entity<EditorState>,
    /// Words that changed.
    words: RangeDecorationCollection,
    _events: Vec<Subscription>,
}

pub struct DiffView {
    model: Entity<RepoModel>,
    source: DiffSource,
    change: FileChange,
    panes: [Option<Pane>; 2],
    shown: Rc<RefCell<Shown>>,
    compare_task: Option<Task<()>>,
    /// Side that the user scrolls. The other one follows.
    leader: Rc<Cell<usize>>,
    /// Place of the leader that the other side was last put at.
    followed: Point<Pixels>,
    /// Side of the cursor: the last one that had the focus.
    side: usize,
    /// Line of the cursor when it was last drawn.
    line: usize,
    /// Last row toggled, where a shift click starts from.
    anchor: Option<usize>,
    /// Middle column on screen.
    column: Rc<Cell<Bounds<Pixels>>>,
    /// Both sides tell who wrote their lines.
    is_blamed: bool,
    ignores_spaces: bool,
    /// Only spaces changed, and they are left out.
    has_only_spaces: bool,
    /// The choice of the view covers the end of the bar.
    pub has_selector: bool,
    _release: Subscription,
}

impl EventEmitter<DiffViewEvent> for DiffView {}

impl DiffView {
    pub fn new(
        model: Entity<RepoModel>,
        source: DiffSource,
        change: FileChange,
        versions: Versions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        on_change(cx, Self::color);
        cx.observe_global::<SharedLayout>(|this, cx| {
            let ignores_spaces: bool = appearance(cx).ignores_spaces;
            if this.ignores_spaces == ignores_spaces { return; }
            this.ignores_spaces = ignores_spaces;
            this.compare(cx);
        })
        .detach();
        let release: Subscription = cx.on_release(|this, cx| give_back(this.shown.take(), cx));
        let mut view: Self = Self {
            model,
            source,
            change: change.clone(),
            panes: [None, None],
            shown: Rc::default(),
            compare_task: None,
            leader: Rc::new(Cell::new(1)),
            followed: Point::default(),
            side: 1,
            line: 0,
            anchor: None,
            column: Rc::default(),
            is_blamed: false,
            ignores_spaces: appearance(cx).ignores_spaces,
            has_only_spaces: false,
            has_selector: false,
            _release: release,
        };
        view.follow(change, versions, 0, window, cx);
        view.show_block(0, cx);
        view
    }

    /// Gives the focus to the text that has the cursor.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor(self.side) else { return };
        editor.update(cx, |editor, cx| editor.focus_text(window, cx));
    }

    fn set_side(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.side = side;
        for (index, pane) in self.panes.iter().enumerate() {
            let Some(pane) = pane else { continue };
            pane.editor.update(cx, |editor, cx| editor.keep_active_line(index == side, window, cx));
        }
        cx.notify();
    }

    /// Editor of a side, the one before first.
    pub fn editor(&self, side: usize) -> Option<&Entity<FileEditor>> {
        self.panes[side].as_ref().map(|pane| &pane.editor)
    }

    /// What there is to say when both sides are the same.
    pub fn sameness(&self) -> Option<&'static str> {
        let has_both: bool = self.panes.iter().all(Option::is_some);
        if !has_both || !self.shown.borrow().diff.blocks.is_empty() { return None; }
        if self.has_only_spaces { return Some(tr("Only spaces changed")); }
        Some(match self.change.old_path {
            Some(_) => tr("File was renamed, its contents are identical"),
            None => tr("Contents are identical"),
        })
    }

    /// Takes what was read again. `saves` tells whether the file was written since. Returns false when it was read too
    /// early to be used.
    pub fn follow(
        &mut self,
        change: FileChange,
        versions: Versions,
        saves: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.change = change;
        let Versions { diff, sides } = versions;
        let mut is_taken: bool = true;
        let old: Option<Rope> = self.panes[0].as_ref().map(|pane| pane.state.read(cx).text().clone());
        for (side, version) in sides.into_iter().enumerate() {
            let Some((file, role)) = version else {
                self.panes[side] = None;
                continue;
            };
            match self.panes[side].as_ref().filter(|pane| pane.editor.read(cx).role() == role) {
                Some(pane) => {
                    is_taken &= pane.editor.update(cx, |editor, cx| {
                        let saves: usize = if side == 1 { saves } else { editor.saves() };
                        editor.follow_disk(file, None, saves, window, cx)
                    });
                }
                None => {
                    let pane: Pane = self.open(side, file, role, window, cx);
                    if let Some(old) = self.panes[side].replace(pane) {
                        self.take_cursor(side, &old.editor, window, cx);
                    }
                }
            }
        }
        let side: usize = if self.panes[self.side].is_some() { self.side } else { 1 - self.side };
        self.set_side(side, window, cx);
        if self.panes[self.leader.get()].is_none() {
            self.leader.set(1 - self.leader.get());
        }
        self.follow_committed(old.as_ref(), cx);
        // the text can be ahead of the disk
        let is_ahead: bool = self.editor(1).is_some_and(|editor| !is_taken || editor.read(cx).is_edited(cx));
        if is_ahead {
            self.shown.borrow_mut().diff.is_divisible = diff.is_divisible;
            self.compare(cx);
            give_back(Shown { diff, ..Shown::default() }, cx);
            return is_taken;
        }
        self.compare_task = None;
        self.set_diff(diff, cx);
        self.drop_missing_rows(cx);
        is_taken
    }

    /// Puts the cursor where it was in the editor that this side had.
    fn take_cursor(&self, side: usize, old: &Entity<FileEditor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor(side) else { return };
        let line: usize = old.read(cx).line(cx);
        let had_focus: bool = old.read(cx).has_focus(window, cx);
        editor.update(cx, |editor, cx| {
            editor.go_to_line(line, cx);
            if had_focus {
                editor.focus_text(window, cx);
            }
        });
    }

    fn open(&self, side: usize, file: TextFile, role: Role, window: &mut Window, cx: &mut Context<Self>) -> Pane {
        let path: String = match (side, &self.change.old_path) {
            (0, Some(path)) => path.clone(),
            _ => self.change.path.clone(),
        };
        let model: Entity<RepoModel> = self.model.clone();
        let editor: Entity<FileEditor> = cx.new(|cx| FileEditor::new(model, path, file, None, role, window, cx));
        editor.update(cx, |editor, _| editor.is_blame_after = side == 1);
        let state: Entity<EditorState> = editor.read(cx).state.clone();
        let provider: Rc<Side> = Rc::new(Side {
            shown: self.shown.clone(),
            index: side,
            model: self.model.clone(),
        });
        let words: RangeDecorationCollection = state.update(cx, |state, cx| {
            state.set_spacer_provider(Some(provider.clone()), cx);
            state.create_line_decorations_collection(provider, cx);
            state.create_range_decorations_collection(Vec::new(), cx)
        });
        let events: Vec<Subscription> = vec![
            cx.subscribe(&editor, |this, _, event, cx| match event {
                FileEditorEvent::Edited => this.compare(cx),
                FileEditorEvent::Reload => cx.emit(DiffViewEvent::Reload),
                FileEditorEvent::Blame(is_blamed) => this.set_blamed(*is_blamed, cx),
                FileEditorEvent::Arranged => {
                    cx.emit(DiffViewEvent::Blame);
                    cx.notify();
                }
                FileEditorEvent::Scrolled => cx.notify(),
            }),
            cx.subscribe_in(&state, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::Focus) {
                    this.set_side(side, window, cx);
                }
            }),
            cx.observe(&state, move |this, _, cx| {
                this.keep_level(cx);
                this.follow_cursor(cx);
            }),
        ];
        Pane { editor, state, words, _events: events }
    }

    /// The arrows depend on the line of the cursor.
    fn follow_cursor(&mut self, cx: &mut Context<Self>) {
        let line: usize = self.editor(self.side).map_or(0, |editor| editor.read(cx).line(cx));
        if self.line == line { return; }
        self.line = line;
        cx.notify();
    }

    /// Where the leader was scrolled to, unless the other side is there too.
    fn new_offset(&self, cx: &App) -> Option<Point<Pixels>> {
        let leader: &Pane = self.panes[self.leader.get()].as_ref()?;
        Some(leader.state.read(cx).scroll_offset()).filter(|offset| *offset != self.followed)
    }

    /// Scrolls the other side along.
    fn keep_level(&mut self, cx: &mut Context<Self>) {
        let Some(offset) = self.new_offset(cx) else { return };
        self.followed = offset;
        if let Some(other) = &self.panes[1 - self.leader.get()] {
            other.state.update(cx, |state, cx| state.set_scroll_offset(offset, cx));
        }
        cx.notify();
    }

    /// Compares both texts as they are on screen, ahead of what git tells once they are saved.
    fn compare(&mut self, cx: &mut Context<Self>) {
        self.compare_task = None;
        let [before, after] = self.panes.each_ref().map(|pane| {
            pane.as_ref().map_or_else(Rope::default, |pane| pane.state.read(cx).text().clone())
        });
        let is_divisible: bool = self.shown.borrow().diff.is_divisible;
        let compare = move |before: &Rope, after: &Rope| {
            let mut diff: FileDiff = diff::between(&before.to_string(), &after.to_string());
            diff.is_divisible = is_divisible;
            diff
        };
        if before.len().max(after.len()) <= SMALL_TEXT {
            self.set_diff(compare(&before, &after), cx);
            return;
        }
        let compared: Task<FileDiff> = cx
            .background_executor()
            .spawn(async move { memory::on_own_thread(|| compare(&before, &after)) });
        self.compare_task = Some(cx.spawn(async move |this, cx| {
            let diff: FileDiff = compared.await;
            let _ = this.update(cx, |this, cx| this.set_diff(diff, cx));
        }));
    }

    fn set_diff(&mut self, mut diff: FileDiff, cx: &mut Context<Self>) {
        if self.ignores_spaces {
            diff.ignore_spaces();
        }
        let lines: [usize; 2] =
            self.panes.each_ref().map(|pane| pane.as_ref().map_or(0, |pane| pane.state.read(cx).text().lines_len()));
        let path: Option<String> = (self.source == DiffSource::Worktree).then(|| self.change.path.clone());
        self.has_only_spaces = diff.blocks.is_empty() && diff.hides_spaces();
        let old: Shown = self.shown.replace(Shown { path, ..Shown::new(diff, lines) });
        give_back(old, cx);
        self.color(cx);
        self.arrange_blame(cx);
        cx.notify();
    }

    /// Marks the words that changed, and what has nothing beside it.
    fn color(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown.clone();
        let shown = shown.borrow();
        for (side, pane) in self.panes.iter().enumerate() {
            let Some(pane) = pane else { continue };
            let text: &Rope = pane.state.read(cx).text();
            let words: Vec<RangeDecoration> = shown
                .diff
                .rows
                .iter()
                .filter_map(|row| row.side(side))
                .enumerate()
                .filter_map(|(line, content)| {
                    let word: Range<usize> = content.emphasis()?;
                    let start: usize = text.line_start_offset(line);
                    let word: RangeDecoration = RangeDecoration::new(start + word.start..start + word.end);
                    Some(word.with_style(RangeDecorationStyle::Fill).with_color(rgb(DIFF_CHANGED_WORD).into()))
                })
                .collect();
            pane.words.set(words, cx);
            pane.state.update(cx, |state, cx| state.refresh_spacers(cx));
        }
    }

    /// Version whose commits are named beside a side. None when no commit has it.
    fn target(&self, side: usize) -> Option<Target> {
        let FileChange { path, old_path, .. } = &self.change;
        let old: Option<String> = old_path.clone();
        match self.source {
            DiffSource::Commit { id, .. } if side == 1 => Some(Target { commit: Some(id), names: vec![path.clone()] }),
            DiffSource::Commit { parent, .. } => {
                Some(Target { commit: Some(parent?), names: vec![old.unwrap_or_else(|| path.clone())] })
            }
            // the edited side comes from the committed one
            DiffSource::Worktree => {
                self.panes[0].as_ref()?;
                Some(Target { commit: None, names: old.into_iter().chain([path.clone()]).collect() })
            }
        }
        .filter(|_| self.panes[side].is_some())
    }

    /// Why nobody can be named beside this diff.
    pub fn blame_refusal(&self) -> Option<&'static str> {
        let has_target: bool = [0, 1].into_iter().any(|side| self.target(side).is_some());
        (!has_target).then_some(NOT_COMMITTED)
    }

    pub fn is_blamed(&self) -> bool {
        self.is_blamed
    }

    pub fn is_blaming(&self, cx: &App) -> bool {
        self.panes.iter().flatten().any(|pane| pane.editor.read(cx).is_blaming(cx))
    }

    pub fn set_blamed(&mut self, is_blamed: bool, cx: &mut Context<Self>) {
        self.is_blamed = is_blamed;
        self.arrange_blame(cx);
        cx.emit(DiffViewEvent::Blame);
        cx.notify();
    }

    /// Gives its blame to each side, or takes it back.
    fn arrange_blame(&self, cx: &mut Context<Self>) {
        let refusal: Result<(), &'static str> = self.blame_refusal().map_or(Ok(()), Err);
        for (side, pane) in self.panes.iter().enumerate() {
            let Some(pane) = pane else { continue };
            let target: Option<Target> = self.target(side).filter(|_| self.is_blamed);
            // the version of a commit is the one on screen
            let is_edited: bool = target.is_some() && side == 1 && self.source == DiffSource::Worktree;
            let changes: Vec<LineChange> = if is_edited { self.shown.borrow().diff.changes() } else { Vec::new() };
            pane.editor.update(cx, |editor, cx| {
                editor.diff_blame = Some(refusal);
                editor.show_blame(target, changes, cx);
            });
        }
    }

    /// Reads who wrote the lines again when the committed text is not the `old` one anymore.
    fn follow_committed(&self, old: Option<&Rope>, cx: &mut Context<Self>) {
        let Some((old, pane)) = old.zip(self.panes[0].as_ref()).filter(|_| self.is_blamed) else { return };
        let is_new: bool = pane.state.read(cx).text() != old;
        self.follow_blame_of(is_new, cx);
    }

    /// Reads who wrote the lines again, if there are other commits.
    pub fn follow_blame(&self, cx: &mut Context<Self>) {
        self.follow_blame_of(false, cx);
    }

    fn follow_blame_of(&self, is_new: bool, cx: &mut Context<Self>) {
        for (side, pane) in self.panes.iter().enumerate() {
            let Some((pane, target)) = pane.as_ref().zip(self.target(side)) else { continue };
            pane.editor.update(cx, |editor, cx| editor.follow_blame_of(target, is_new, cx));
        }
    }

    /// Changed file whose rows can be picked for the next commit.
    fn divisible(&self) -> Option<&str> {
        let is_divisible: bool = self.source == DiffSource::Worktree && self.shown.borrow().diff.is_divisible;
        is_divisible.then_some(self.change.path.as_str())
    }

    /// Same as `divisible`, for what is on screen: the simple interface commits whole files.
    fn pickable(&self, cx: &App) -> Option<&str> {
        self.divisible().filter(|_| !is_simple(cx))
    }

    /// Rows edited since they were picked are not part of the commit anymore.
    fn drop_missing_rows(&self, cx: &mut Context<Self>) {
        let Some(path) = self.divisible() else { return };
        let shown = self.shown.borrow();
        self.model.update(cx, |model, cx| {
            let inclusion: &Inclusion = model.inclusion(path);
            if !matches!(inclusion, Inclusion::Rows(_)) { return; }
            let valid: Inclusion = inclusion.with_rows(&shown.keys, &[], true);
            if valid != *inclusion {
                model.include([path.to_owned()], &valid, cx);
            }
        });
    }

    fn include_rows(&self, rows: Range<usize>, is_included: bool, cx: &mut Context<Self>) {
        let Some(path) = self.divisible() else { return };
        let shown = self.shown.borrow();
        let keys: Vec<RowKey> = shown.diff.rows.get(rows).unwrap_or_default().iter().filter_map(|row| row.key).collect();
        self.model.update(cx, |model, cx| {
            let inclusion: Inclusion = model.inclusion(path).with_rows(&shown.keys, &keys, is_included);
            model.include([path.to_owned()], &inclusion, cx);
        });
    }

    /// Changes around the cursor.
    fn around(&self, cx: &App) -> Around {
        self.editor(self.side).map_or_else(Around::default, |editor| {
            self.shown.borrow().around(self.side, editor.read(cx).line(cx))
        })
    }

    /// Puts the cursor at the start of a change, on the side where it is.
    fn show_block(&mut self, block: usize, cx: &mut Context<Self>) {
        let shown = self.shown.clone();
        let shown = shown.borrow();
        let (Some(rows), Some(editor)) = (shown.diff.blocks.get(block), self.editor(self.side).cloned()) else { return };
        let line: usize = shown.lines_of(rows, self.side).start;
        editor.update(cx, |editor, cx| editor.go_to_line(line, cx));
        self.show_row(rows.start, cx);
    }

    fn go_to_block(&mut self, block: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = block {
            self.show_block(block, cx);
        }
        self.focus(window, cx);
    }

    /// Brings a row to the first half of the panel.
    fn show_row(&mut self, row: usize, cx: &mut Context<Self>) {
        // both are only there once drawn: following the leader until then would take the other one back
        self.leader.set(self.side);
        self.followed = self.panes[self.side].as_ref().map_or(self.followed, |pane| pane.state.read(cx).scroll_offset());
        for pane in self.panes.iter().flatten() {
            pane.state.update(cx, |state, cx| {
                let height: Pixels = state.input_bounds().size.height;
                let above: Pixels = if height > px(0.) { height / 3. } else { LINE_HEIGHT * ROWS_ABOVE as f32 };
                let top: Pixels = (LINE_HEIGHT * row as f32 - above).max(px(0.));
                state.set_scroll_offset(point(px(0.), -top), cx);
            });
        }
        cx.notify();
    }

    /// Shows a line of the version after, counted from zero, or the ones deleted before it.
    pub fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown.clone();
        let shown = shown.borrow();
        let rows: &[DiffRow] = &shown.diff.rows;
        let mut row: usize = shown.rows[1].get(line).map_or(rows.len().saturating_sub(1), |row| *row as usize);
        while row > 0 && rows.get(row).is_some_and(|row| row.kind == RowKind::Context) {
            if rows[row - 1].kind != RowKind::Removed { break; }
            row -= 1;
        }
        if let Some(editor) = self.editor(1).cloned() {
            self.set_side(1, window, cx);
            editor.update(cx, |editor, cx| editor.focus_line(line, window, cx));
        }
        self.show_row(row, cx);
    }

    /// Row and box at a place of the window.
    fn box_at(&self, position: Point<Pixels>, cx: &App) -> Option<(usize, BoxKind)> {
        let (area, top): (Bounds<Pixels>, Pixels) = rows_area(self.state(cx)?);
        let column: Bounds<Pixels> = self.column.get();
        if position.y < area.top() || position.y > area.bottom() || position.y < top { return None; }
        let row: usize = ((position.y - top) / LINE_HEIGHT) as usize;
        let place: Point<Pixels> = point(column.left(), top + LINE_HEIGHT * row as f32);
        let bounds: Bounds<Pixels> = Bounds::new(place, size(column.size.width, LINE_HEIGHT));
        [BoxKind::Block, BoxKind::Line].into_iter().find(|kind| kind.bounds(bounds).contains(&position)).map(|kind| (row, kind))
    }

    /// Editor that tells where the rows are.
    fn state<'a>(&self, cx: &'a App) -> Option<&'a EditorState> {
        let pane: &Pane = self.panes[self.leader.get()].as_ref().or(self.panes[1].as_ref()).or(self.panes[0].as_ref())?;
        Some(pane.state.read(cx))
    }

    fn on_click(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        let ClickEvent::Mouse(click) = event else { return };
        let Some((index, kind)) = self.box_at(click.up.position, cx) else { return };
        if self.box_at(click.down.position, cx) != Some((index, kind)) { return; }
        let Some(path) = self.pickable(cx) else { return };
        let shown = self.shown.clone();
        let shown = shown.borrow();
        let Some(key) = shown.diff.rows.get(index).and_then(|row| row.key) else { return };
        let inclusion: &Inclusion = self.model.read(cx).inclusion(path);
        match kind {
            BoxKind::Block => {
                let Some(rows) = shown.block_at(index) else { return };
                let is_all: bool = shown.block_box(rows.clone(), inclusion).is_all;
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

    fn render_tools(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.shown.borrow();
        let blocks: usize = shown.diff.blocks.len();
        let Around { previous, current, next }: Around = self.around(cx);
        let position: String = match (blocks, current) {
            // the banner tells
            (0, _) => String::new(),
            (1, _) => tr("1 change").to_owned(),
            (_, Some(current)) => text!("Change {value} of {blocks}", value = current + 1, blocks),
            (_, None) => text!("{blocks} changes", blocks),
        };
        let picked: Option<(usize, usize)> = self.pickable(cx).map(|path| {
            let inclusion: &Inclusion = self.model.read(cx).inclusion(path);
            let included: usize = match inclusion {
                Inclusion::None => 0,
                Inclusion::Rows(_) => shown.keys.iter().filter(|key| inclusion.contains(key)).count(),
                Inclusion::All => shown.keys.len(),
            };
            (included, shown.keys.len())
        });
        toolbar()
            .overflow_hidden()
            .child(
                icon_button("previous-change", "arrow-up", tr("Previous change"), previous.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.go_to_block(this.around(cx).previous, window, cx))),
            )
            .child(
                icon_button("next-change", "arrow-down", tr("Next change"), next.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.go_to_block(this.around(cx).next, window, cx))),
            )
            .when_some(picked.filter(|(_, count)| *count > 0), |bar, (included, count)| {
                let is_all: bool = included == count;
                let label: String = match included {
                    0 => tr("Not in the commit").into(),
                    _ if is_all => tr("In the commit").into(),
                    _ => text!("{included} of {count} lines in the commit", included, count),
                };
                bar.child(separator()).child(
                    labelled_checkbox("pick-file", included > 0, is_all, label).on_click(cx.listener(move |this, _, _, cx| {
                        let rows: usize = this.shown.borrow().diff.rows.len();
                        this.include_rows(0..rows, !is_all, cx);
                    })),
                )
            })
            .child(div().flex_1())
            // an option already on stays visible, so that it can be turned off
            .when(self.ignores_spaces || !is_simple(cx), |bar| {
                bar.child(toggle_button("ignore-spaces", "space", tr("Ignore spaces"), self.ignores_spaces).on_click(|_, _, cx| {
                    update_appearance(cx, |appearance| appearance.ignores_spaces = !appearance.ignores_spaces);
                }))
            })
            .child(
                div()
                    .flex_none()
                    .pr(if self.has_selector { SELECTOR_ROOM } else { px(8.) })
                    .text_color(rgb(TEXT_DIM))
                    .child(position),
            )
    }

    fn render_side(&self, side: usize, room: Pixels, cx: &mut Context<Self>) -> Div {
        let content: AnyElement = match self.editor(side) {
            Some(editor) => {
                editor.update(cx, |editor, _| editor.set_room(room));
                editor.clone().into_any_element()
            }
            None => empty_state(if side == 0 { tr("New file") } else { tr("Deleted file") }).into_any_element(),
        };
        let typed: Rc<Cell<usize>> = self.leader.clone();
        let is_there: bool = self.panes[side].is_some();
        let view: Entity<Self> = cx.entity();
        let edge = canvas(|_, _, _| (), move |bounds, (), window, cx| view.read(cx).paint_edge(side, bounds, window, cx));
        let view: Entity<Self> = cx.entity();
        let caret = canvas(|_, _, _| (), move |_, (), window, cx| view.read(cx).paint_caret(side, window, cx));
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(is_there, |view| {
                let clicked = cx.listener(move |this, _, window, cx| {
                    this.leader.set(side);
                    this.set_side(side, window, cx);
                });
                view.capture_any_mouse_down(clicked)
                    .capture_key_down(move |_, _, _| typed.set(side))
            })
            .child(div().absolute().inset_0().child(edge.size_full()))
            .child(content)
            .child(div().absolute().inset_0().child(caret.size_full()))
    }

    /// The side under the wheel leads. The texts keep it for themselves, so this goes before them.
    fn render_lead(&self) -> Div {
        let (leader, column): (Rc<Cell<usize>>, Rc<Cell<Bounds<Pixels>>>) = (self.leader.clone(), self.column.clone());
        let has_both: bool = self.panes.iter().all(Option::is_some);
        let listen = canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, _| {
                    let column: Bounds<Pixels> = column.get();
                    let is_here: bool = event.position.y >= column.top() && event.position.y <= column.bottom();
                    if phase.capture() && has_both && is_here {
                        leader.set(usize::from(event.position.x > column.center().x));
                    }
                });
            },
        );
        div().absolute().child(listen)
    }

    fn render_middle(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_pickable: bool = self.pickable(cx).is_some();
        let (view, column): (Entity<Self>, Rc<Cell<Bounds<Pixels>>>) = (cx.entity(), self.column.clone());
        let rows = canvas(
            move |bounds, _, _| column.set(bounds),
            move |bounds, (), window, cx| {
                // a text that scrolled to its cursor only tells it now
                if view.read(cx).new_offset(cx).is_some() {
                    let view: Entity<Self> = view.clone();
                    cx.defer(move |cx| view.update(cx, |view, cx| view.keep_level(cx)));
                }
                let border = |left: Pixels| fill(Bounds::new(point(left, bounds.top()), size(px(1.), bounds.size.height)), rgb(BORDER));
                window.paint_quad(border(bounds.left()));
                if !is_pickable { return; }
                window.paint_quad(border(bounds.right() - px(1.)));
                view.read(cx).paint_boxes(bounds, window, cx);
            },
        );
        div()
            .id("middle")
            .flex_none()
            .h_full()
            .w(if is_pickable { BOXES_WIDTH } else { px(1.) })
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| this.on_click(event, cx)))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta: Pixels = event.delta.pixel_delta(LINE_HEIGHT).y;
                if let Some(pane) = &this.panes[this.leader.get()] {
                    pane.state.update(cx, |state, cx| state.scroll_by_y_f64(f64::from(f32::from(delta)), cx));
                }
            }))
            .child(rows.size_full())
    }

    /// The colors of an editor stop before its scrollbar.
    fn paint_edge(&self, side: usize, pane: Bounds<Pixels>, window: &mut Window, cx: &App) {
        let Some(state) = self.panes[side].as_ref().map(|pane| pane.state.read(cx)) else { return };
        let (area, top): (Bounds<Pixels>, Pixels) = rows_area(state);
        let (first, count): (usize, usize) = rows_on_screen(area, top);
        let inclusion: Option<&Inclusion> = self.pickable(cx).map(|path| self.model.read(cx).inclusion(path));
        let right: Pixels = pane.right() - self.editor(side).map_or(px(0.), |editor| editor.read(cx).room_after());
        for (index, row) in self.shown.borrow().diff.rows.iter().enumerate().skip(first).take(count) {
            let color: Option<Hsla> =
                if row.side(side).is_some() { color_of(row, inclusion) } else { Some(rgb(DIFF_EMPTY).into()) };
            let Some(color) = color else { continue };
            let place: Point<Pixels> = point(area.right(), top + LINE_HEIGHT * index as f32);
            let edge: Bounds<Pixels> = Bounds::new(place, size(right - area.right(), LINE_HEIGHT));
            window.paint_quad(fill(edge.intersect(&Bounds::from_corners(area.origin, pane.bottom_right())), color));
        }
    }

    /// Cursor of a diff that does not have the focus.
    fn paint_caret(&self, side: usize, window: &mut Window, cx: &App) {
        if side != self.side { return; }
        let Some(state) = self.panes[side].as_ref().map(|pane| pane.state.read(cx)) else { return };
        if state.focus_handle(cx).is_focused(window) && window.is_window_active() { return; }
        let cursor: usize = state.cursor();
        let (Some(place), Some(text)) = (state.range_to_bounds(&(cursor..cursor)), state.text_bounds()) else { return };
        let area: Bounds<Pixels> = state.input_bounds();
        let left: Pixels = text.left() - state.scroll_offset().x;
        let clip: Bounds<Pixels> = Bounds::from_corners(point(left, area.top()), area.bottom_right());
        let height: Pixels = LINE_HEIGHT * CARET_HEIGHT;
        let origin: Point<Pixels> = place.origin + point(px(0.), (LINE_HEIGHT - height) / 2.);
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            window.paint_quad(fill(Bounds::new(origin, size(CARET_WIDTH, height)), rgb(TEXT)));
        });
    }

    fn paint_boxes(&self, column: Bounds<Pixels>, window: &mut Window, cx: &App) {
        let (Some(state), Some(path)) = (self.state(cx), self.pickable(cx)) else { return };
        let (area, top): (Bounds<Pixels>, Pixels) = rows_area(state);
        let (first, count): (usize, usize) = rows_on_screen(area, top);
        let inclusion: &Inclusion = self.model.read(cx).inclusion(path);
        let shown = self.shown.borrow();
        let clip: Bounds<Pixels> =
            Bounds::from_corners(point(column.left(), area.top()), point(column.right(), area.bottom()));
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            for (index, row) in shown.diff.rows.iter().enumerate().skip(first).take(count) {
                let Some(key) = &row.key else { continue };
                let place: Point<Pixels> = point(column.left(), top + LINE_HEIGHT * index as f32);
                let bounds: Bounds<Pixels> = Bounds::new(place, size(column.size.width, LINE_HEIGHT));
                if let Some(rows) = shown.block_at(index) {
                    let BlockBox { is_any, is_all } = shown.block_box(rows, inclusion);
                    BoxKind::Block.paint(bounds, is_any, !is_all, window, cx);
                }
                BoxKind::Line.paint(bounds, inclusion.contains(key), false, window, cx);
            }
        });
    }

    /// Goes on with a file that has another path.
    pub fn set_path(&mut self, path: String, cx: &mut Context<Self>) {
        self.change.path = path.clone();
        self.shown.borrow_mut().path = (self.source == DiffSource::Worktree).then(|| path.clone());
        if let Some(editor) = self.editor(1) {
            editor.update(cx, |editor, cx| editor.set_path(path, cx));
        }
    }
}

/// Room of the text of an editor, and top of its first row, which can be out of it.
pub fn rows_area(state: &EditorState) -> (Bounds<Pixels>, Pixels) {
    let area: Bounds<Pixels> = state.input_bounds();
    (area, area.top() + state.scroll_offset().y)
}

/// First row on screen, and how many there are.
pub fn rows_on_screen(area: Bounds<Pixels>, top: Pixels) -> (usize, usize) {
    (((area.top() - top).max(px(0.)) / LINE_HEIGHT) as usize, (area.size.height / LINE_HEIGHT) as usize + 2)
}

fn give_back(shown: Shown, cx: &App) {
    if shown.diff.rows.is_empty() { return; }
    let work = async move {
        drop(shown);
        memory::give_back();
    };
    cx.background_executor().spawn(work).detach();
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let heights: [Pixels; 2] =
            [0, 1].map(|side| self.editor(side).map_or(px(0.), |editor| editor.read(cx).bars_height(cx)));
        let room: Pixels = heights[0].max(heights[1]);
        div().flex().flex_col().size_full().child(self.render_tools(cx)).child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(self.render_lead())
                .child(self.render_side(0, room, cx))
                .child(self.render_middle(cx))
                .child(self.render_side(1, room, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(before: &str, after: &str) -> Shown {
        Shown::new(diff::between(before, after), [before, after].map(|text| text.split('\n').count()))
    }

    fn around(previous: Option<usize>, current: Option<usize>, next: Option<usize>) -> Around {
        Around { previous, current, next }
    }

    /// Rows that an editor shows, once the blank ones are there.
    fn height(shown: &Shown, side: usize, lines: usize) -> usize {
        lines + shown.blanks[side].iter().map(|blank| blank.rows).sum::<usize>()
    }

    #[test]
    fn arrows_depend_on_the_line_of_the_cursor() {
        let one: Shown = shown("a\nb\nc\n", "a\nB\nc\n");
        for side in [0, 1] {
            assert_eq!(one.around(side, 0), around(None, None, Some(0)));
            assert_eq!(one.around(side, 1), around(None, Some(0), None));
            assert_eq!(one.around(side, 2), around(Some(0), None, None));
        }
        assert_eq!(shown("a\n", "a\n").around(1, 0), Around::default());
    }

    #[test]
    fn a_change_without_lines_on_a_side_is_at_the_next_one() {
        // two lines added after "a", "d" deleted
        let both: Shown = shown("a\nb\nc\nd\ne\n", "a\nnew\nnew\nb\nc\ne\n");
        assert_eq!(both.around(0, 0), around(None, None, Some(0)));
        assert_eq!(both.around(0, 1), around(None, Some(0), Some(1)));
        assert_eq!(both.around(0, 2), around(Some(0), None, Some(1)));
        assert_eq!(both.around(0, 3), around(Some(0), Some(1), None));
        assert_eq!(both.around(1, 2), around(None, Some(0), Some(1)));
        assert_eq!(both.around(1, 5), around(Some(0), Some(1), None));
    }

    #[test]
    fn arrows_go_through_every_change_of_both_sides() {
        let texts: [(&str, &str); 6] = [
            ("a\nb\nc\nd\ne\n", "new\na\nc\nD\ne\nlast\n"),
            ("a\nb\nc", "a\nc\nmore\nmore"),
            ("a\nb\nc\nmore", "b\nc"),
            ("a", "a\nb"),
            ("", "a\nb\n"),
            ("a\nb\n", ""),
        ];
        for (before, after) in texts {
            let shown: Shown = shown(before, after);
            let blocks: &[Range<usize>] = &shown.diff.blocks;
            for side in [0, 1] {
                for (index, block) in blocks.iter().enumerate() {
                    let line: usize = shown.lines_of(block, side).start;
                    assert!(line < shown.lines[side], "{before:?} {after:?}");
                    let expected: Around =
                        around(index.checked_sub(1), Some(index), Some(index + 1).filter(|next| *next < blocks.len()));
                    assert_eq!(shown.around(side, line), expected, "{before:?} {after:?}");
                }
            }
        }
    }

    #[test]
    fn both_sides_stay_level() {
        let texts: [(&str, &str); 7] = [
            ("a\nb\nc\n", "a\nx\ny\nc\n"),
            ("a\nb\nc", "a\n"),
            ("a\n", "a\nb"),
            ("", "a\nb\n"),
            ("a\nb\n", ""),
            ("a\nb\nc\nd\n", "b\nc\nnew\nnew\nd\nlast"),
            ("same\n", "same\n"),
        ];
        for (before, after) in texts {
            let shown: Shown = shown(before, after);
            let lines: [usize; 2] = shown.lines;
            assert_eq!(height(&shown, 0, lines[0]), height(&shown, 1, lines[1]), "{before:?} {after:?}");
            for side in [0, 1] {
                for (line, row) in shown.rows[side].iter().enumerate() {
                    let above = |blank: &&Blank| blank.line < line || blank.line == line && blank.is_above;
                    let blanks: usize = shown.blanks[side].iter().filter(above).map(|blank| blank.rows).sum();
                    assert_eq!(line + blanks, *row as usize, "{before:?} {after:?}");
                }
            }
        }
    }
}
