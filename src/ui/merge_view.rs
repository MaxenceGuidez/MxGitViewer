//! File in conflict: yours on the left, theirs on the right, and between them the result, which is the file itself. Three
//! editors kept level by blank rows, with the answers of a conflict in the row over it.

use super::diff_view::{rows_area, rows_on_screen};
use super::file_editor::{FileEditor, FileEditorEvent, Role, SMALL_TEXT};
use super::layout::{is_simple, update_appearance};
use super::model::RepoModel;
use super::prompt::{self, Prompt};
use super::theme::*;
use super::widgets::{TextButton, button, icon, icon_button, separator, text_link, toggle_button, toolbar};
use crate::memory;
use gpui::{
    AnyElement, App, AppContext as _, AvailableSpace, Bounds, ContentMask, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::Disableable as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{
    EditorState, LineDecoration, LineDecorationProvider, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle,
    Spacer, SpacerProvider,
};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::filesystem::text::{NotEditable, TextFile};
use mx_git_viewer::git::merge::{self, Answer, Block, BlockKind, Merge};
use mx_git_viewer::git::{command, diff};
use mx_git_viewer::language::{english, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::ConflictView;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

/// Pane of the result, between yours and theirs.
const RESULT: usize = 1;
const TITLES_HEIGHT: Pixels = px(28.);
/// Under this, a row over a conflict only has its buttons.
const WIDE_PANE: Pixels = px(330.);

const READ_ONLY: NotEditable = NotEditable(later("Only the result in the middle can be edited"));
pub const PANES_ICON: &str = "columns-3";
pub const MARKERS_ICON: &str = "code";
const HAS_OPEN: &str = later("Resolve the conflicts first");

pub enum MergeViewEvent {
    /// The content of the disk is needed.
    Reload,
}

/// Merge on screen, shared with the editors that show it.
#[derive(Default)]
struct Shown {
    blocks: Vec<Block>,
    /// First row of every block.
    tops: Vec<usize>,
    /// Of every conflict.
    answers: Vec<Answer>,
    /// How many lines each text has.
    lines: [usize; 3],
    /// Words that yours and theirs do not share in the conflicts without an answer.
    words: [Vec<Range<usize>>; 2],
}

/// Rows over the lines of a block.
fn heads(block: &Block) -> usize {
    usize::from(matches!(block.kind, BlockKind::Conflict(_)))
}

fn height(block: &Block) -> usize {
    heads(block) + block.lines.iter().map(Range::len).max().unwrap_or_default()
}

impl Shown {
    fn new(merge: &Merge) -> Self {
        let blocks: Vec<Block> = merge.blocks();
        let mut tops: Vec<usize> = Vec::with_capacity(blocks.len());
        let mut row: usize = 0;
        for block in &blocks {
            tops.push(row);
            row += height(block);
        }
        let answers: Vec<Answer> = (0..merge.count()).map(|index| merge.answer(index)).collect();
        let texts: [&str; 3] = [merge.side(0), merge.result(), merge.side(1)];
        let mut shown: Self =
            Self { blocks, tops, answers, lines: texts.map(|text| text.split('\n').count()), words: Default::default() };
        shown.words = shown.words_of([texts[0], texts[2]]);
        shown
    }

    fn words_of(&self, sides: [&str; 2]) -> [Vec<Range<usize>>; 2] {
        let mut words: [Vec<Range<usize>>; 2] = Default::default();
        if self.open() == 0 { return words; }
        let starts: [Vec<usize>; 2] = sides.map(|text| {
            [0].into_iter().chain(text.match_indices('\n').map(|(place, _)| place + 1)).chain([text.len() + 1]).collect()
        });
        for block in &self.blocks {
            let BlockKind::Conflict(index) = block.kind else { continue };
            if self.answers[index] != Answer::Open { continue; }
            let lines: [&Range<usize>; 2] = [&block.lines[0], &block.lines[2]];
            let [yours, theirs]: [&str; 2] = [0, 1].map(|side| {
                let start: usize = starts[side][lines[side].start];
                // with the ending of its last line
                &sides[side][start..starts[side][lines[side].end].min(sides[side].len()).max(start)]
            });
            let compared: diff::FileDiff = diff::between(yours, theirs);
            for side in [0, 1] {
                let rows = compared.rows.iter().filter_map(|row| row.side(side)).take(lines[side].len()).enumerate();
                words[side].extend(rows.filter_map(|(line, content)| {
                    let start: usize = starts[side][lines[side].start + line];
                    content.emphasis().map(|word| start + word.start..start + word.end)
                }));
            }
        }
        words
    }

    fn open(&self) -> usize {
        self.answers.iter().filter(|answer| **answer == Answer::Open).count()
    }

    /// Behind the lines of a block, and behind the rows that it lacks.
    fn colors(&self, block: &Block, pane: usize) -> (Option<Color>, Color) {
        match block.kind {
            BlockKind::Same => (None, DIFF_EMPTY),
            BlockKind::Conflict(index) => match self.answers[index] {
                Answer::Open => (Some(CONFLICT), CONFLICT),
                answer => {
                    let is_there: bool = pane == RESULT || answer.has(pane / 2);
                    (Some(if is_there { RESOLVED } else { DIFF_EMPTY }), DIFF_EMPTY)
                }
            },
            BlockKind::Changed(author) => {
                let is_there: bool = pane == RESULT || author == Some(pane / 2);
                let is_deleted: bool = block.lines[RESULT].is_empty();
                let color: Option<Color> = if is_there { Some(DIFF_CHANGED) } else { is_deleted.then_some(DIFF_EMPTY) };
                (color, DIFF_EMPTY)
            }
        }
    }

    /// Blocks that have some of these lines, or blank rows beside one of them.
    fn blocks_in(&self, pane: usize, lines: &Range<usize>) -> &[Block] {
        let start: usize = self.blocks.partition_point(|block| block.lines[pane].end < lines.start);
        let end: usize = self.blocks.partition_point(|block| block.lines[pane].start <= lines.end);
        &self.blocks[start..end.max(start)]
    }

    /// Row of a conflict, the one of its answers.
    fn row_of(&self, conflict: usize) -> Option<usize> {
        let index: usize = self.blocks.iter().position(|block| block.kind == BlockKind::Conflict(conflict))?;
        Some(self.tops[index])
    }

    /// Blocks with some of these rows.
    fn on_screen(&self, rows: Range<usize>) -> impl Iterator<Item = (usize, &Block)> {
        let start: usize = self.tops.partition_point(|top| *top <= rows.start).saturating_sub(1);
        self.tops[start..].iter().copied().zip(&self.blocks[start..]).take_while(move |(top, _)| *top < rows.end)
    }
}

/// Keeps a text level with the others, and colors its lines.
struct Level {
    shown: Rc<RefCell<Shown>>,
    pane: usize,
}

impl SpacerProvider for Level {
    fn spacers(&self, lines: Range<usize>, _: &App) -> Vec<Spacer> {
        let shown = self.shown.borrow();
        let count: usize = shown.lines[self.pane];
        let mut spacers: Vec<Spacer> = Vec::new();
        let mut add = |line: usize, rows: usize, color: Color| {
            if rows == 0 || count == 0 { return; }
            let spacer: Spacer =
                if line < count { Spacer::above(line, rows) } else { Spacer::below(count - 1, rows) };
            if lines.contains(&spacer.line()) {
                spacers.push(spacer.with_background(rgb(color).into()));
            }
        };
        for block in shown.blocks_in(self.pane, &lines) {
            let own: &Range<usize> = &block.lines[self.pane];
            let (color, blank): (Option<Color>, Color) = shown.colors(block, self.pane);
            add(own.start, heads(block), color.unwrap_or(blank));
            add(own.end, height(block) - heads(block) - own.len(), blank);
        }
        spacers
    }
}

impl LineDecorationProvider for Level {
    fn line_decorations(&self, lines: Range<usize>, _: &App) -> Vec<LineDecoration> {
        let shown = self.shown.borrow();
        let mut decorations: Vec<LineDecoration> = Vec::new();
        for block in shown.blocks_in(self.pane, &lines) {
            let own: &Range<usize> = &block.lines[self.pane];
            let Some(color) = shown.colors(block, self.pane).0 else { continue };
            let on_screen: Range<usize> = own.start.max(lines.start)..own.end.min(lines.end);
            decorations.extend(on_screen.map(|line| LineDecoration::new(line).with_background(rgb(color).into())));
        }
        decorations
    }
}

struct Pane {
    editor: Entity<FileEditor>,
    state: Entity<EditorState>,
    words: RangeDecorationCollection,
    _events: Vec<Subscription>,
}

pub struct MergeView {
    model: Entity<RepoModel>,
    path: String,
    merge: Rc<RefCell<Merge>>,
    panes: [Pane; 3],
    shown: Rc<RefCell<Shown>>,
    align_task: Option<Task<()>>,
    /// Text that the user scrolls. The others follow.
    leader: Rc<Cell<usize>>,
    /// Place of the leader that the others were last put at.
    followed: Point<Pixels>,
    /// Texts on screen.
    area: Rc<Cell<Bounds<Pixels>>>,
    _release: Subscription,
}

impl EventEmitter<MergeViewEvent> for MergeView {}

impl MergeView {
    /// `file` is the one on the disk.
    pub fn new(
        model: Entity<RepoModel>,
        path: String,
        merge: Merge,
        file: TextFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sides: [TextFile; 2] = [0, 1].map(|side| TextFile::shown(merge.side(side).to_owned()));
        let merge: Rc<RefCell<Merge>> = Rc::new(RefCell::new(merge));
        let shown: Rc<RefCell<Shown>> = Rc::default();
        let [yours, theirs] = sides.map(|side| {
            let (model, path): (Entity<RepoModel>, String) = (model.clone(), path.clone());
            cx.new(|cx| FileEditor::new(model, path, side, None, Role::Side(Some(READ_ONLY)), window, cx))
        });
        let result: Entity<FileEditor> = {
            let (model, path, merge): (Entity<RepoModel>, String, Rc<RefCell<Merge>>) = (model.clone(), path.clone(), merge.clone());
            cx.new(|cx| FileEditor::for_merge(model, path, file, merge, window, cx))
        };
        let mut index: usize = 0;
        let panes: [Pane; 3] = [yours, result, theirs].map(|editor| {
            index += 1;
            Self::watch(editor, Level { shown: shown.clone(), pane: index - 1 }, cx)
        });
        let release: Subscription = cx.on_release(|this, cx| {
            let shown: Shown = this.shown.take();
            let work = async move {
                drop(shown);
                memory::give_back();
            };
            cx.background_executor().spawn(work).detach();
        });
        on_change(cx, Self::color);
        let mut view: Self = Self {
            model,
            path,
            merge,
            panes,
            shown,
            align_task: None,
            leader: Rc::new(Cell::new(RESULT)),
            followed: Point::default(),
            area: Rc::default(),
            _release: release,
        };
        view.align(cx);
        view.go_to(0, cx);
        view
    }

    fn watch(editor: Entity<FileEditor>, level: Level, cx: &mut Context<Self>) -> Pane {
        let state: Entity<EditorState> = editor.read(cx).state.clone();
        let level: Rc<Level> = Rc::new(level);
        let words: RangeDecorationCollection = state.update(cx, |state, cx| {
            state.set_spacer_provider(Some(level.clone()), cx);
            state.create_line_decorations_collection(level, cx);
            state.create_range_decorations_collection(Vec::new(), cx)
        });
        let events: Vec<Subscription> = vec![
            cx.subscribe(&editor, |this, _, event, cx| match event {
                FileEditorEvent::Edited => this.align(cx),
                FileEditorEvent::Reload => cx.emit(MergeViewEvent::Reload),
                FileEditorEvent::Arranged | FileEditorEvent::Scrolled | FileEditorEvent::Blame(_) => cx.notify(),
            }),
            cx.observe(&state, |this, _, cx| this.keep_level(cx)),
        ];
        Pane { editor, state, words, _events: events }
    }

    /// Editor of yours, of the result or of theirs.
    pub fn editor(&self, pane: usize) -> &Entity<FileEditor> {
        &self.panes[pane].editor
    }

    pub fn result(&self) -> &Entity<FileEditor> {
        self.editor(RESULT)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.result().update(cx, |editor, cx| editor.focus_text(window, cx));
    }

    pub fn set_path(&mut self, path: String, cx: &mut Context<Self>) {
        for pane in &self.panes {
            pane.editor.update(cx, |editor, cx| editor.set_path(path.clone(), cx));
        }
        self.path = path;
    }

    /// Whether what was read again is about the same conflict.
    pub fn is_same(&self, merge: &Merge) -> bool {
        self.merge.borrow().is_same(merge)
    }

    /// Takes what the disk has. Returns false when it was read too early to be used.
    pub fn follow(&mut self, file: TextFile, saves: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_taken: bool =
            self.result().clone().update(cx, |editor, cx| editor.follow_disk(file, None, saves, window, cx));
        self.align(cx);
        is_taken
    }

    fn new_offset(&self, cx: &App) -> Option<Point<Pixels>> {
        let offset: Point<Pixels> = self.panes[self.leader.get()].state.read(cx).scroll_offset();
        Some(offset).filter(|offset| *offset != self.followed)
    }

    fn keep_level(&mut self, cx: &mut Context<Self>) {
        let Some(offset) = self.new_offset(cx) else { return };
        self.scroll_to(offset, cx);
    }

    fn scroll_to(&mut self, offset: Point<Pixels>, cx: &mut Context<Self>) {
        self.followed = offset;
        for (index, pane) in self.panes.iter().enumerate() {
            if index != self.leader.get() {
                pane.state.update(cx, |state, cx| state.set_scroll_offset(offset, cx));
            }
        }
        cx.notify();
    }

    fn align(&mut self, cx: &mut Context<Self>) {
        self.align_task = None;
        let merge = self.merge.borrow();
        let length: usize = merge.side(0).len().max(merge.side(1).len()).max(merge.result().len());
        if length <= SMALL_TEXT {
            let shown: Shown = Shown::new(&merge);
            drop(merge);
            self.set_shown(shown, cx);
            return;
        }
        let copy: Merge = merge.clone();
        drop(merge);
        let aligned: Task<Shown> =
            cx.background_executor().spawn(async move { memory::on_own_thread(|| Shown::new(&copy)) });
        self.align_task = Some(cx.spawn(async move |this, cx| {
            let shown: Shown = aligned.await;
            let _ = this.update(cx, |this, cx| this.set_shown(shown, cx));
        }));
    }

    fn set_shown(&mut self, shown: Shown, cx: &mut Context<Self>) {
        let is_first: bool = self.shown.borrow().blocks.is_empty();
        self.shown.replace(shown);
        self.color(cx);
        // a large one was not ready when the view opened
        if is_first {
            self.go_to(0, cx);
        }
        cx.notify();
    }

    fn color(&mut self, cx: &mut Context<Self>) {
        for (index, pane) in self.panes.iter().enumerate() {
            if index != RESULT {
                let words: Vec<RangeDecoration> = self.shown.borrow().words[index / 2]
                    .iter()
                    .map(|word| {
                        let word: RangeDecoration = RangeDecoration::new(word.clone());
                        word.with_style(RangeDecorationStyle::Fill).with_color(rgb(CONFLICT_WORD).into())
                    })
                    .collect();
                pane.words.set(words, cx);
            }
            pane.state.update(cx, |state, cx| state.refresh_spacers(cx));
        }
    }

    /// Conflicts that the arrows go through: the ones without an answer, or all of them once there are none left.
    fn stops(&self) -> Vec<(usize, usize)> {
        let shown = self.shown.borrow();
        let is_done: bool = shown.open() == 0;
        let conflicts = shown.blocks.iter().filter_map(|block| match block.kind {
            BlockKind::Conflict(index) => Some((index, block.lines[RESULT].start)),
            _ => None,
        });
        conflicts.filter(|(index, _)| is_done || shown.answers[*index] == Answer::Open).collect()
    }

    /// Goes to the next conflict from the cursor, or to the first one from the last.
    fn go_on(&mut self, is_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let line: usize = self.result().read(cx).line(cx);
        let stops: Vec<(usize, usize)> = self.stops();
        let next: Option<&(usize, usize)> = if is_back {
            stops.iter().rev().find(|(_, start)| *start < line).or(stops.last())
        } else {
            stops.iter().find(|(_, start)| *start > line).or(stops.first())
        };
        if let Some((conflict, _)) = next {
            self.go_to(*conflict, cx);
        }
        self.focus(window, cx);
    }

    fn go_to(&mut self, conflict: usize, cx: &mut Context<Self>) {
        let (row, line): (usize, usize) = {
            let shown = self.shown.borrow();
            let kind: BlockKind = BlockKind::Conflict(conflict);
            let Some(block) = shown.blocks.iter().find(|block| block.kind == kind) else { return };
            (shown.row_of(conflict).unwrap_or_default(), block.lines[RESULT].start)
        };
        self.result().update(cx, |editor, cx| editor.go_to_line(line, cx));
        self.leader.set(RESULT);
        self.followed = self.panes[RESULT].state.read(cx).scroll_offset();
        for pane in &self.panes {
            pane.state.update(cx, |state, cx| {
                let height: Pixels = state.input_bounds().size.height;
                let above: Pixels = if height > px(0.) { height / 3. } else { LINE_HEIGHT * 8. };
                state.set_scroll_offset(point(px(0.), -(LINE_HEIGHT * row as f32 - above).max(px(0.))), cx);
            });
        }
        cx.notify();
    }

    fn resolve(&mut self, conflicts: &[usize], answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        self.result().clone().update(cx, |editor, cx| editor.resolve(conflicts, answer, window, cx));
    }

    fn resolve_all(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<usize> = self.merge.borrow().open_ones();
        self.resolve(&open, Answer::Open.with(side), window, cx);
    }

    fn mark_as_resolved(&mut self, cx: &mut Context<Self>) {
        if self.merge.borrow().open() > 0 { return; }
        if !self.result().clone().update(cx, |editor, cx| editor.save_now(cx)) {
            self.model.update(cx, |model, cx| model.notice(tr("The result could not be saved, so nothing was marked"), true, cx));
            return;
        }
        let path: String = self.path.clone();
        let job = move |workdir: &std::path::Path| command::run_on_paths(workdir, &["add", "--all"], &[path]);
        self.model.update(cx, |model, cx| model.execute(later("Resolving…"), None, job, cx).detach());
    }

    fn ask_start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view: Entity<Self> = cx.entity();
        let prompt: Prompt = Prompt::new(tr("Start over?"), tr("Start over"))
            .message(tr("Every conflict of this file comes back. Your answers and your edits in the result are lost."))
            .danger();
        prompt::open(prompt, window, cx, move |_, _, cx| {
            view.update(cx, |this, cx| {
                // nothing is left to write over what Git brings back
                this.result().clone().update(cx, |editor, cx| editor.save_now(cx));
                let path: String = this.path.clone();
                let job = move |workdir: &std::path::Path| merge::start_over(workdir, &path);
                let done: Task<bool> = this.model.update(cx, |model, cx| model.execute(later("Starting over…"), None, job, cx));
                cx.spawn(async move |this, cx| {
                    if done.await {
                        let _ = this.update(cx, |_, cx| cx.emit(MergeViewEvent::Reload));
                    }
                })
                .detach();
            });
        });
    }

    fn render_tools(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.shown.borrow();
        let (count, open): (usize, usize) = (shown.answers.len(), shown.open());
        let has_stops: bool = count > 0;
        let (glyph, color, text): (&str, Color, String) = match (open, count) {
            (0, _) => ("circle-check", GREEN, tr("No conflict left").to_owned()),
            (1, 1) => ("triangle-alert", RED, tr("1 conflict").to_owned()),
            (open, count) if open == count => ("triangle-alert", RED, text!("{count} conflicts", count)),
            (open, count) => ("triangle-alert", RED, text!("{open} of {count} conflicts left", open, count)),
        };
        let done: TextButton = button("mark-resolved", tr("Mark as resolved"))
            .primary()
            .disabled(open > 0)
            .on_click(cx.listener(|this, _, _, cx| this.mark_as_resolved(cx)));
        toolbar()
            .overflow_hidden()
            .child(
                icon_button("previous-conflict", "arrow-up", tr("Previous conflict"), has_stops)
                    .on_click(cx.listener(|this, _, window, cx| this.go_on(true, window, cx))),
            )
            .child(
                icon_button("next-conflict", "arrow-down", tr("Next conflict"), has_stops)
                    .on_click(cx.listener(|this, _, window, cx| this.go_on(false, window, cx))),
            )
            .child(separator())
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.))
                    .px(px(4.))
                    .child(icon(glyph, px(15.), rgb(color)))
                    .child(div().truncate().child(text)),
            )
            .child(div().flex_1())
            .child(
                icon_button("start-over", "rotate-ccw", tr("Start over"), true)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_start_over(window, cx))),
            )
            .when(!is_simple(cx), |bar| bar.children(view_buttons(ConflictView::Panes)))
            .child(if open > 0 { done.tooltip(tr(HAS_OPEN)) } else { done })
    }

    fn render_title(&self, pane: usize, cx: &mut Context<Self>) -> Div {
        let has_open: bool = self.shown.borrow().open() > 0;
        let name: &str = [tr("Yours"), tr("Result"), tr("Theirs")][pane];
        let detail: String = if pane == RESULT { String::new() } else { self.merge.borrow().titles[pane / 2].clone() };
        let all = |id: &'static str, side: usize, cx: &mut Context<Self>| {
            accept_link(id, side, tr("Accept all"), tr("Answers every conflict left with this side"))
                .on_click(cx.listener(move |this, _, window, cx| this.resolve_all(side, window, cx)))
        };
        let title: Div = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_baseline()
            .gap(px(8.))
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().min_w_0().truncate().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(detail));
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .h(TITLES_HEIGHT)
            .items_center()
            .px(px(10.))
            .gap(px(8.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .when(pane > 0, |title| title.border_l_1())
            .when(pane == 2 && has_open, |bar| bar.child(all("accept-all-theirs", 1, cx)))
            .child(title)
            .when(pane == 0 && has_open, |bar| bar.child(all("accept-all-yours", 0, cx)))
    }

    fn render_pane(&self, pane: usize, room: Pixels, cx: &mut Context<Self>) -> Div {
        let editor: Entity<FileEditor> = self.panes[pane].editor.clone();
        editor.update(cx, |editor, _| editor.set_room(room));
        let (clicked, typed): (Rc<Cell<usize>>, Rc<Cell<usize>>) = (self.leader.clone(), self.leader.clone());
        let (edges, heads, level): (Entity<Self>, Entity<Self>, Entity<Self>) = (cx.entity(), cx.entity(), cx.entity());
        let edge = canvas(|_, _, _| (), move |bounds, (), window, cx| edges.read(cx).paint_edge(pane, bounds, window, cx));
        // drawn once the text is in place, so that they never lag behind it
        let answers = canvas(
            move |bounds, window, cx| Self::lay_out_heads(&heads, pane, bounds, window, cx),
            move |_, (clip, mut heads), window, cx| {
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    for head in &mut heads {
                        head.paint(window, cx);
                    }
                });
                // a text that scrolled to its cursor only tells it now
                if level.read(cx).new_offset(cx).is_some() {
                    let level: Entity<Self> = level.clone();
                    cx.defer(move |cx| level.update(cx, |view, cx| view.keep_level(cx)));
                }
            },
        );
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(pane > 0, |view| view.border_l_1().border_color(rgb(BORDER)))
            .capture_any_mouse_down(move |_, _, _| clicked.set(pane))
            .capture_key_down(move |_, _, _| typed.set(pane))
            .child(div().absolute().inset_0().child(edge.size_full()))
            .child(editor)
            .child(div().absolute().inset_0().child(answers.size_full()))
    }

    /// The text under the wheel leads. The texts keep it for themselves, so this goes before them.
    fn render_lead(&self) -> Div {
        let (leader, area): (Rc<Cell<usize>>, Rc<Cell<Bounds<Pixels>>>) = (self.leader.clone(), self.area.clone());
        let placed: Rc<Cell<Bounds<Pixels>>> = area.clone();
        let listen = canvas(
            move |bounds, _, _| placed.set(bounds),
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, _| {
                    let area: Bounds<Pixels> = area.get();
                    if !phase.capture() || !area.contains(&event.position) { return; }
                    let share: f32 = (event.position.x - area.left()) / area.size.width;
                    leader.set(((share * 3.) as usize).min(2));
                });
            },
        );
        div().absolute().inset_0().child(listen.size_full())
    }

    /// The colors of an editor stop before its scrollbar.
    fn paint_edge(&self, pane: usize, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
        let (area, top): (Bounds<Pixels>, Pixels) = rows_area(self.panes[pane].state.read(cx));
        let (first, count): (usize, usize) = rows_on_screen(area, top);
        let visible: Bounds<Pixels> = Bounds::from_corners(point(area.right(), area.top()), bounds.bottom_right());
        let shown = self.shown.borrow();
        for (row, block) in shown.on_screen(first..first + count) {
            let (color, blank): (Option<Color>, Color) = shown.colors(block, pane);
            let filled: usize = heads(block) + block.lines[pane].len();
            let mut paint = |rows: Range<usize>, color: Option<Color>| {
                let Some(color) = color.filter(|_| !rows.is_empty()) else { return };
                let at = |rows: usize| top + LINE_HEIGHT * (row + rows) as f32;
                let part: Bounds<Pixels> =
                    Bounds::from_corners(point(visible.left(), at(rows.start)), point(visible.right(), at(rows.end)));
                window.paint_quad(fill(part.intersect(&visible), rgb(color)));
            };
            paint(0..filled, color);
            paint(filled..height(block), Some(blank));
        }
    }

    /// Rows over the conflicts on screen, with the room that they can be painted in.
    fn lay_out_heads(
        view: &Entity<Self>,
        pane: usize,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> (Bounds<Pixels>, Vec<AnyElement>) {
        let this: &Self = view.read(cx);
        let (area, top): (Bounds<Pixels>, Pixels) = rows_area(this.panes[pane].state.read(cx));
        let (first, count): (usize, usize) = rows_on_screen(area, top);
        let clip: Bounds<Pixels> = Bounds::from_corners(point(bounds.left(), area.top()), bounds.bottom_right());
        let width: Pixels = area.right() - bounds.left();
        let shown = this.shown.borrow();
        let heads: Vec<(Pixels, AnyElement)> = shown
            .on_screen(first..first + count)
            .filter_map(|(row, block)| {
                let BlockKind::Conflict(conflict) = block.kind else { return None };
                let place: Pixels = top + LINE_HEIGHT * row as f32;
                if place + LINE_HEIGHT <= area.top() { return None; }
                let answer: Answer = shown.answers[conflict];
                let head: Div = match pane {
                    RESULT => this.render_answer(view, conflict, answer, width >= WIDE_PANE),
                    _ => render_choice(view, conflict, answer, pane / 2),
                };
                Some((place, head.w(width).into_any_element()))
            })
            .collect();
        drop(shown);
        let heads: Vec<AnyElement> = window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            let room: gpui::Size<AvailableSpace> =
                size(AvailableSpace::Definite(width), AvailableSpace::Definite(LINE_HEIGHT));
            heads
                .into_iter()
                .map(|(place, mut head)| {
                    head.prepaint_as_root(point(bounds.left(), place), room, window, cx);
                    head
                })
                .collect()
        });
        (clip, heads)
    }

    /// Row over a conflict in the result: what it became.
    fn render_answer(&self, view: &Entity<Self>, conflict: usize, answer: Answer, is_wide: bool) -> Div {
        let count: usize = self.shown.borrow().answers.len();
        let is_empty: bool = self.merge.borrow().is_base_empty(conflict);
        let link = |id: &'static str, label: &'static str, tooltip: &'static str, answer: Answer| {
            let view: Entity<Self> = view.clone();
            text_link((id, conflict), label)
                .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
                .on_click(move |_, window, cx| view.update(cx, |this, cx| this.resolve(&[conflict], answer, window, cx)))
        };
        let text: String = match answer {
            Answer::Open if count == 1 => tr("Conflict").to_owned(),
            Answer::Open => text!("Conflict {value} of {count}", value = conflict + 1, count),
            Answer::Kept if is_empty => tr("Neither").to_owned(),
            Answer::Kept => tr("Original lines").to_owned(),
            Answer::Yours => tr("Yours").to_owned(),
            Answer::Theirs => tr("Theirs").to_owned(),
            Answer::YoursThenTheirs => tr("Yours, then theirs").to_owned(),
            Answer::TheirsThenYours => tr("Theirs, then yours").to_owned(),
            Answer::Edited => tr("Edited").to_owned(),
        };
        let is_open: bool = answer == Answer::Open;
        let (glyph, color): (&str, Color) = if is_open { ("triangle-alert", RED) } else { ("check", GREEN) };
        let keep: (&str, &str) = if is_empty {
            (tr("Neither"), tr("Leave out the lines of both sides"))
        } else {
            (tr("Keep original"), tr("Keep these lines, that both sides changed"))
        };
        head()
            .when(is_wide || !is_open, |head| {
                head.child(icon(glyph, px(12.), rgb(color)))
                    .child(div().min_w_0().truncate().text_color(rgb(color)).child(text))
            })
            .child(div().flex_1())
            .when(is_open, |head| {
                head.child(link("accept-both", tr("Accept both"), tr("Lines of yours, then of theirs"), Answer::YoursThenTheirs))
                    .child(link("keep-original", keep.0, keep.1, Answer::Kept))
            })
            .when(!is_open, |head| head.child(link("reopen", tr("Undo"), tr("Brings the conflict back"), Answer::Open)))
    }
}

fn head() -> Div {
    div()
        .flex()
        .items_center()
        .h(LINE_HEIGHT)
        .px(px(8.))
        .gap(px(10.))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(UI_FONT)
        .text_size(SMALL_FONT_SIZE)
}

/// Link with an arrow to the result, on the side where it is.
/// Both ways to see a conflict, with the current one lit.
pub fn view_buttons(current: ConflictView) -> [Stateful<Div>; 2] {
    let ways: [(ConflictView, &'static str, &str, &str); 2] = [
        (ConflictView::Panes, "show-panes", PANES_ICON, tr("Three panes")),
        (ConflictView::Markers, "show-markers", MARKERS_ICON, tr("Git markers: the file as Git writes it, to edit by hand")),
    ];
    ways.map(|(view, id, glyph, tooltip)| {
        toggle_button(id, glyph, tooltip.to_owned(), view == current)
            .on_click(move |_, _, cx| update_appearance(cx, |appearance| appearance.conflicts = view))
    })
}

fn accept_link(
    id: impl Into<gpui::ElementId>,
    side: usize,
    label: &'static str,
    tooltip: impl Into<SharedString>,
) -> Stateful<Div> {
    let tooltip: SharedString = tooltip.into();
    let arrow = |glyph: &str| icon(glyph, px(13.), rgb(LINK));
    text_link(id, "")
        .when(side == 1, |link| link.child(arrow("chevrons-left")))
        .child(label)
        .on_click(move |_, _, _| logs::action(format_args!("Link “{}”, side {side}", english(label))))
        .when(side == 0, |link| link.child(arrow("chevrons-right")))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

/// Row over a conflict in a side: how to take it.
fn render_choice(view: &Entity<MergeView>, conflict: usize, answer: Answer, side: usize) -> Div {
    let row: Div = head().when(side == 0, |row| row.justify_end());
    if answer.has(side) {
        return row
            .text_color(rgb(GREEN))
            .child(icon("check", px(12.), rgb(GREEN)))
            .child(div().child(tr("Accepted")));
    }
    let is_added: bool = answer.has(1 - side);
    let (label, tooltip): (&str, &str) = match (is_added, side) {
        (true, 0) => (tr("Add yours"), tr("Adds these lines after theirs")),
        (true, _) => (tr("Add theirs"), tr("Adds these lines after yours")),
        (false, 0) => (tr("Accept yours"), tr("Puts these lines in the result")),
        (false, _) => (tr("Accept theirs"), tr("Puts these lines in the result")),
    };
    let view: Entity<MergeView> = view.clone();
    let id: &str = if side == 0 { "accept-yours" } else { "accept-theirs" };
    row.child(accept_link((id, conflict), side, label, tooltip).on_click(move |_, window, cx| {
        view.update(cx, |this, cx| this.resolve(&[conflict], answer.with(side), window, cx));
    }))
}

impl Render for MergeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room: Pixels = self.panes.iter().map(|pane| pane.editor.read(cx).bars_height(cx)).fold(px(0.), Pixels::max);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_tools(cx))
            .child(div().flex().flex_none().children([0, 1, 2].map(|pane| self.render_title(pane, cx))))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_lead())
                    .children([0, 1, 2].map(|pane| self.render_pane(pane, room, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge() -> Merge {
        let disk: &str = "a\n<<<<<<< HEAD\nmy line\n=======\nits line\nmore\n>>>>>>> other\nc\nnew\nd\n";
        let sides: [String; 2] = ["a\nmy line\nc\nd\n", "a\nits line\nmore\nc\nnew\nd\n"].map(str::to_owned);
        Merge::new("a\nb\nc\nd\n".to_owned(), sides, false, disk)
    }

    #[test]
    fn the_three_texts_stay_level() {
        let mut merge: Merge = merge();
        for answer in [Answer::Open, Answer::Yours, Answer::YoursThenTheirs, Answer::Kept] {
            let text: String = merge.resolve(&[0], answer);
            merge.follow(&text);
            let shown: Rc<RefCell<Shown>> = Rc::new(RefCell::new(Shown::new(&merge)));
            let heights: [usize; 3] = [0, 1, 2].map(|pane| {
                let blocks = &shown.borrow().blocks;
                let blanks: usize = blocks.iter().map(|block| height(block) - block.lines[pane].len()).sum();
                shown.borrow().lines[pane] + blanks
            });
            assert!(heights.iter().all(|height| *height == heights[0]), "{answer:?} {heights:?}");
        }
    }

    #[test]
    fn words_are_the_ones_of_the_conflicts_left() {
        let mut merge: Merge = merge();
        let shown: Shown = Shown::new(&merge);
        assert_eq!(shown.words[0].iter().map(|word| &merge.side(0)[word.clone()]).collect::<Vec<&str>>(), ["my"]);
        assert_eq!(shown.words[1].iter().map(|word| &merge.side(1)[word.clone()]).collect::<Vec<&str>>(), ["its"]);
        assert_eq!((shown.open(), shown.row_of(0)), (1, Some(1)));
        let text: String = merge.resolve(&[0], Answer::Theirs);
        merge.follow(&text);
        assert!(Shown::new(&merge).words.iter().all(Vec::is_empty));
    }
}
