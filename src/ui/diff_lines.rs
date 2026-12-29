//! Lines of a file or of a diff, painted straight to the window: elements for each part of each line would cost more
//! than their text, on every frame of a scroll.

use super::highlight::{Highlighter, Spans, Syntax};
use super::search_bar::Criteria;
use super::theme::*;
use gpui::{
    App, BorderStyle, Bounds, ContentMask, Element, ElementId, GlobalElementId, HighlightStyle, Hsla, InspectorElementId,
    LayoutId, Pixels, Point, Rgba, ShapedLine, SharedString, Style, TextAlign, TextRun, TextStyle, TransformationMatrix,
    Window, combine_highlights, fill, point, px, quad, relative, rgb, rgba, size, transparent_black,
};
use gpui_base::input::{Rope, SearchMatcher};
use mx_git_viewer::git::diff::{DiffRow, FileDiff, Line, RowKind};
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::rc::Rc;

pub const LINE_HEIGHT: Pixels = px(20.);

const NUMBER_WIDTH: Pixels = px(48.);
const NUMBER_MARGIN: Pixels = px(10.);
const NUMBER_COLOR: u32 = 0x5a5d63;
const BOXES_WIDTH: Pixels = px(46.);
/// Left and size of the box of a block, then of the one of a line, in the middle column.
const BLOCK_BOX: (Pixels, Pixels) = (px(7.), px(15.));
const LINE_BOX: (Pixels, Pixels) = (px(27.), px(13.));

const SELECTED_ROW: u32 = 0x5b8ff94d;

/// Shaped lines kept on each side of the ones on screen.
const KEPT_ROWS: usize = 40;

/// Opacity of the rows left out of the commit.
const LEFT_OUT_OPACITY: f32 = 0.5;

/// Tells which lines start inside a block comment, on each side. Their colors are worked out when they show up.
pub struct Comments {
    syntax: Syntax,
    left: Vec<bool>,
    right: Vec<bool>,
}

impl Comments {
    pub fn read(diff: &FileDiff, syntax: Syntax) -> Self {
        let side = |line: fn(&DiffRow) -> Option<&Line>| -> Vec<bool> {
            let mut highlighter: Highlighter = Highlighter::new(syntax);
            let starts = diff.rows.iter().map(|row| {
                let is_in_block: bool = highlighter.is_in_block();
                if let Some(line) = line(row) {
                    highlighter.skip(diff.text(line));
                }
                is_in_block
            });
            starts.collect()
        };
        Self { syntax, left: side(|row| row.left.as_ref()), right: side(|row| row.right.as_ref()) }
    }
}

/// How a row is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowLook {
    /// Line of a file, on the whole width.
    File,
    Diff { kind: RowKind, is_left_out: bool },
}

impl RowLook {
    pub fn of(kind: RowKind, is_left_out: bool) -> Self {
        Self::Diff { kind, is_left_out }
    }

    fn opacity(self) -> f32 {
        if matches!(self, Self::Diff { is_left_out: true, .. }) { LEFT_OUT_OPACITY } else { 1. }
    }

    fn background(self, has_line: bool) -> Option<Hsla> {
        let Self::Diff { kind, .. } = self else { return None };
        let color: u32 = match kind {
            RowKind::Context => return None,
            RowKind::Added | RowKind::Removed if !has_line => DIFF_EMPTY,
            RowKind::Changed => DIFF_CHANGED,
            RowKind::Added => DIFF_ADDED,
            RowKind::Removed => DIFF_REMOVED,
        };
        Some(Hsla::from(rgb(color)).opacity(self.opacity()))
    }

    fn word(self) -> Option<Rgba> {
        let Self::Diff { kind, .. } = self else { return None };
        match kind {
            RowKind::Context => None,
            RowKind::Changed => Some(rgb(DIFF_CHANGED_WORD)),
            RowKind::Added => Some(rgb(DIFF_ADDED_WORD)),
            RowKind::Removed => Some(rgb(DIFF_REMOVED_WORD)),
        }
    }
}

/// Number and text of a line, ready to paint.
pub struct ShapedSide {
    number: ShapedLine,
    text: ShapedLine,
}

type Halves = [Option<Rc<ShapedSide>>; 2];

/// Shapes the lines that show up, and keeps them while they stay on screen.
#[derive(Default)]
pub struct Shaper {
    rows: FxHashMap<usize, (RowLook, Halves)>,
}

impl Shaper {
    pub fn clear(&mut self) {
        self.rows = FxHashMap::default();
    }

    /// Forgets what is far from these rows. The list also asks for the first one on every frame, to measure it.
    pub fn keep_around(&mut self, range: &Range<usize>) {
        if range.len() < 2 || self.rows.len() < range.len() + 2 * KEPT_ROWS { return; }
        let kept: Range<usize> = range.start.saturating_sub(KEPT_ROWS)..range.end + KEPT_ROWS;
        self.rows.retain(|row, _| kept.contains(row) || *row == 0);
    }

    pub fn shape(&mut self, index: usize, diff: &FileDiff, comments: &Comments, look: RowLook, window: &Window) -> Halves {
        if let Some((known, halves)) = self.rows.get(&index) && *known == look { return halves.clone(); }
        let row: &DiffRow = &diff.rows[index];
        let style: TextStyle = window.text_style();
        let side = |line: Option<&Line>, starts: &[bool]| -> Option<Rc<ShapedSide>> {
            let line: &Line = line?;
            let spans: Spans = Highlighter::resume(comments.syntax, starts[index]).line(diff.text(line));
            Some(Rc::new(shape_side(line, diff.text(line), spans, look, &style, window)))
        };
        let left: Option<Rc<ShapedSide>> =
            if look == RowLook::File { None } else { side(row.left.as_ref(), &comments.left) };
        let halves: Halves = [left, side(row.right.as_ref(), &comments.right)];
        self.rows.insert(index, (look, halves.clone()));
        halves
    }
}

fn shape_side(line: &Line, text: &str, spans: Spans, look: RowLook, style: &TextStyle, window: &Window) -> ShapedSide {
    let opacity: f32 = look.opacity();
    let run = |length: usize, highlight: HighlightStyle| -> TextRun {
        let run: TextRun = style.clone().highlight(highlight).to_run(length);
        TextRun {
            color: run.color.opacity(opacity),
            background_color: run.background_color.map(|color| color.opacity(opacity)),
            ..run
        }
    };
    let emphasis = line.emphasis().zip(look.word()).map(|(range, color)| {
        (range, HighlightStyle { background_color: Some(color.into()), ..HighlightStyle::default() })
    });
    let mut runs: Vec<TextRun> = Vec::with_capacity(2 * spans.len() + 3);
    let mut end: usize = 0;
    for (range, highlight) in combine_highlights(spans, emphasis) {
        if end < range.start {
            runs.push(run(range.start - end, HighlightStyle::default()));
        }
        runs.push(run(range.len(), highlight));
        end = range.end;
    }
    if end < text.len() {
        runs.push(run(text.len() - end, HighlightStyle::default()));
    }
    let number: String = line.number.to_string();
    let number_run: TextRun =
        run(number.len(), HighlightStyle { color: Some(rgb(NUMBER_COLOR).into()), ..HighlightStyle::default() });
    let text_system = window.text_system();
    ShapedSide {
        number: text_system.shape_line(number.into(), FONT_SIZE, &[number_run], None),
        text: text_system.shape_line(text.to_owned().into(), FONT_SIZE, &runs, None),
    }
}

/// Boxes of a changed row, to pick what goes into the commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boxes {
    pub is_included: bool,
    /// On the first row of a block of several.
    pub block: Option<BlockBox>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockBox {
    pub is_any: bool,
    pub is_all: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxKind {
    Block,
    Line,
}

impl BoxKind {
    fn bounds(self, column: Bounds<Pixels>) -> Bounds<Pixels> {
        let (left, side): (Pixels, Pixels) = match self {
            Self::Block => BLOCK_BOX,
            Self::Line => LINE_BOX,
        };
        Bounds::new(column.origin + point(left, (LINE_HEIGHT - side) / 2.), size(side, side))
    }

    /// Box at a position of a list `width` wide, from the top left corner of its row.
    pub fn at(position: Point<Pixels>, width: Pixels) -> Option<Self> {
        let column: Bounds<Pixels> =
            Bounds::new(point(middle_left(width, BOXES_WIDTH), px(0.)), size(BOXES_WIDTH, LINE_HEIGHT));
        [Self::Block, Self::Line].into_iter().find(|kind| kind.bounds(column).contains(&position))
    }

    /// Same look as `widgets::checkbox`.
    fn paint(self, column: Bounds<Pixels>, is_checked: bool, is_partial: bool, window: &mut Window, cx: &App) {
        let bounds: Bounds<Pixels> = self.bounds(column);
        let (border, background): (u32, u32) = if is_checked { (ACCENT, ACCENT) } else { (0x5a5d63, RAISED) };
        window.paint_quad(fill(bounds, rgb(background)).corner_radii(px(3.)));
        window.paint_quad(quad(bounds, px(3.), transparent_black(), px(1.), rgb(border), BorderStyle::Solid));
        if !is_checked { return; }
        let glyph: &str = if is_partial { "icons/minus.svg" } else { "icons/check.svg" };
        let mark: Bounds<Pixels> = Bounds::centered_at(bounds.center(), size(px(11.), px(11.)));
        let color: Hsla = rgb(0xffffff).into();
        let _ = window.paint_svg(mark, SharedString::new_static(glyph), None, TransformationMatrix::unit(), color, cx);
    }
}

/// Between both sides of a diff.
pub enum Middle {
    /// A file has only one side.
    Nothing,
    Line,
    /// Room for the boxes of the lines, whether this one has some or not.
    Column(Option<Boxes>),
}

/// Left of the middle column of a row `width` wide.
fn middle_left(width: Pixels, middle: Pixels) -> Pixels {
    ((width - middle) / 2.).floor()
}

impl Middle {
    fn width(&self) -> Pixels {
        match self {
            Self::Nothing => px(0.),
            Self::Line => px(1.),
            Self::Column(_) => BOXES_WIDTH,
        }
    }
}

/// Part of a line that the search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// None on both sides, which have the same text.
    pub side: Option<usize>,
    pub range: Range<usize>,
    pub is_current: bool,
}

/// Search in the lines of a diff, or of a file that cannot be edited.
pub struct FoundRows {
    pub matcher: SearchMatcher,
    text: Rope,
    /// Place in the text, row and side of every line. Lines that are the same on both sides count once.
    lines: Vec<(usize, usize, Option<usize>)>,
}

impl FoundRows {
    pub fn new(diff: &FileDiff) -> Self {
        let mut text: String = String::new();
        let mut lines: Vec<(usize, usize, Option<usize>)> = Vec::new();
        for (index, row) in diff.rows.iter().enumerate() {
            let is_same: bool = row.kind == RowKind::Context;
            let sides: [Option<&Line>; 2] = [row.left.as_ref().filter(|_| !is_same), row.right.as_ref()];
            for (side, line) in sides.into_iter().enumerate() {
                let Some(line) = line else { continue };
                lines.push((text.len(), index, (!is_same).then_some(side)));
                text.push_str(diff.text(line));
                text.push('\n');
            }
        }
        Self { matcher: SearchMatcher::new(), text: Rope::from(text.as_str()), lines }
    }

    pub fn find(&mut self, criteria: &Criteria) {
        criteria.find(&mut self.matcher, &self.text);
    }

    /// Starts from a row.
    pub fn start_at(&mut self, row: usize) {
        let line: usize = self.lines.partition_point(|(_, index, _)| *index < row);
        self.matcher.update_cursor_by_offset(self.lines.get(line).map_or(0, |(start, ..)| *start));
    }

    /// Row of the current match, and where it is in its line.
    pub fn current(&self) -> Option<(usize, Option<usize>, usize)> {
        let start: usize = self.matcher.matched_ranges().get(self.matcher.current()?)?.start;
        let (from, row, side) = self.lines[self.lines.partition_point(|(from, ..)| *from <= start) - 1];
        Some((row, side, start - from))
    }

    pub fn marks_of(&self, row: usize) -> Vec<Mark> {
        let ranges = self.matcher.matched_ranges();
        let first: usize = self.lines.partition_point(|(_, index, _)| *index < row);
        let mut marks: Vec<Mark> = Vec::new();
        for (index, &(start, _, side)) in self.lines.iter().enumerate().skip(first).take_while(|(_, line)| line.1 == row) {
            let end: usize = self.lines.get(index + 1).map_or(self.text.len(), |line| line.0) - 1;
            let from: usize = ranges.partition_point(|range| range.end <= start);
            marks.extend(ranges.iter().enumerate().skip(from).take_while(|(_, range)| range.start < end).map(|(rank, range)| Mark {
                side,
                range: range.start.max(start) - start..range.end.min(end) - start,
                is_current: self.matcher.current() == Some(rank),
            }));
        }
        marks
    }
}

/// Row of the list.
pub struct LineRow {
    halves: Halves,
    look: RowLook,
    middle: Middle,
    /// How far the text is scrolled to the right.
    horizontal: Pixels,
    is_selected: bool,
    marks: Vec<Mark>,
}

impl LineRow {
    pub fn new(halves: Halves, look: RowLook, middle: Middle, horizontal: Pixels) -> Self {
        Self { halves, look, middle, horizontal, is_selected: false, marks: Vec::new() }
    }

    pub fn selected(self, is_selected: bool) -> Self {
        Self { is_selected, ..self }
    }

    pub fn marked(self, marks: Vec<Mark>) -> Self {
        Self { marks, ..self }
    }

    /// Middle column of a row on screen.
    fn middle_bounds(&self, row: Bounds<Pixels>) -> Bounds<Pixels> {
        let width: Pixels = self.middle.width();
        let left: Pixels = if self.look == RowLook::File { px(0.) } else { middle_left(row.size.width, width) };
        Bounds::new(row.origin + point(left, px(0.)), size(width, row.size.height))
    }

    fn paint_half(&self, side: usize, area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let half: Option<&ShapedSide> = self.halves[side].as_deref();
        if let Some(color) = self.look.background(half.is_some()) {
            window.paint_quad(fill(area, color));
        }
        let Some(ShapedSide { number, text }) = half else { return };
        let number_left: Pixels = NUMBER_WIDTH - NUMBER_MARGIN - number.width().ceil();
        let _ = number.paint(area.origin + point(number_left, px(0.)), LINE_HEIGHT, TextAlign::Left, None, window, cx);
        let clip: Bounds<Pixels> = Bounds::from_corners(area.origin + point(NUMBER_WIDTH, px(0.)), area.bottom_right());
        let origin: Point<Pixels> = clip.origin - point(self.horizontal, px(0.));
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            let _ = text.paint_background(origin, LINE_HEIGHT, TextAlign::Left, None, window, cx);
            for mark in self.marks.iter().filter(|mark| mark.side.is_none_or(|marked| marked == side)) {
                let (left, right): (Pixels, Pixels) = (text.x_for_index(mark.range.start), text.x_for_index(mark.range.end));
                let bounds: Bounds<Pixels> = Bounds::new(origin + point(left, px(0.)), size(right - left, LINE_HEIGHT));
                if !mark.is_current {
                    window.paint_quad(fill(bounds, rgb(FOUND)));
                    continue;
                }
                // the rows and the words that changed are blue too
                window.paint_quad(quad(bounds, px(2.), rgb(FOUND_CURRENT), px(1.), rgb(LINK), BorderStyle::Solid));
            }
            let _ = text.paint(origin, LINE_HEIGHT, TextAlign::Left, None, window, cx);
        });
    }
}

impl Element for LineRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style: Style =
            Style { size: size(relative(1.).into(), LINE_HEIGHT.into()), ..Style::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let area: Bounds<Pixels> = self.middle_bounds(bounds);
        if self.look != RowLook::File {
            self.paint_half(0, Bounds::from_corners(bounds.origin, area.bottom_left()), window, cx);
        }
        self.paint_half(1, Bounds::from_corners(area.top_right(), bounds.bottom_right()), window, cx);
        let border = |left: Pixels| fill(Bounds::new(point(left, area.top()), size(px(1.), area.size.height)), rgb(BORDER));
        if self.is_selected {
            window.paint_quad(fill(bounds, rgba(SELECTED_ROW)));
        }
        match self.middle {
            Middle::Nothing => {}
            Middle::Line => window.paint_quad(border(area.left())),
            Middle::Column(boxes) => {
                window.paint_quad(border(area.left()));
                window.paint_quad(border(area.right() - px(1.)));
                let Some(Boxes { is_included, block }) = boxes else { return };
                if let Some(BlockBox { is_any, is_all }) = block {
                    BoxKind::Block.paint(area, is_any, !is_all, window, cx);
                }
                BoxKind::Line.paint(area, is_included, false, window, cx);
            }
        }
    }
}
