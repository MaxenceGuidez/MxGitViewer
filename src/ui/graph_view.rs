use super::theme::{ROW_HEIGHT, WINDOW, lane_color};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, Hsla, IntoElement as _, PathBuilder, Pixels, Point, Styled as _,
    UniformListDecoration, Window, canvas, fill, point, px, quad, rgb, size,
};
use mx_git_viewer::git::graph::{Edge, RowGraph};
use mx_git_viewer::git::log::Snapshot;
use rustc_hash::FxHashSet;
use std::ops::Range;
use std::sync::Arc;

const LANE_WIDTH: f32 = 15.;
const LEFT_MARGIN: f32 = 15.;
pub const NODE_RADIUS: f32 = 4.;
const RING_RADIUS: f32 = 8.;
const LINE_WIDTH: f32 = 1.5;
/// Wider graphs are clipped so that subjects stay readable.
const MAX_LANES: u16 = 14;

/// Left edge of the text of a row whose graph reaches `lane`.
pub fn text_offset(lane: f32) -> Pixels {
    px(LEFT_MARGIN + (lane.min(f32::from(MAX_LANES - 1)) + 1.) * LANE_WIDTH - 2.)
}

/// Graph rows around a window, padded so that joining edges are known.
pub fn rows_around(snapshot: &Snapshot, range: &Range<usize>) -> (usize, Vec<RowGraph>) {
    let start: usize = range.start.saturating_sub(1);
    let rows: Vec<RowGraph> =
        snapshot.graph.rows(start..range.end + 1, &snapshot.order, &snapshot.commits, &snapshot.extra_parents);
    (start, rows)
}

/// Rightmost lane reached inside a row, so that no edge crosses its text.
///
/// Edges go from the middle of a row to the middle of the next one.
pub fn last_lane(rows: &[RowGraph], index: usize) -> f32 {
    let Some(row) = rows.get(index) else { return 0. };
    let middle = |edge: &Edge| f32::from(edge.from + edge.to) / 2.;
    let above = row.incoming.iter().map(|edge| middle(edge).max(f32::from(edge.to)));
    let next: &[Edge] = rows.get(index + 1).map_or(&[], |next| &next.incoming);
    let below = next.iter().map(|edge| middle(edge).max(f32::from(edge.from)));
    above.chain(below).fold(f32::from(row.column), f32::max)
}

/// Place of the changes that are not committed yet: in a row of their own above the history, joined to their commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uncommitted {
    column: u16,
    color: u16,
    /// Commit they start from.
    head_row: usize,
    head_column: u16,
    /// The commit is too far down to be joined.
    is_apart: bool,
}

impl Uncommitted {
    /// Commits above HEAD that the line can go along.
    const MAX_ROWS: usize = 4_000;

    pub fn place(snapshot: &Snapshot, head_row: usize) -> Self {
        let rows_in = |range: Range<usize>| {
            snapshot.graph.rows(range, &snapshot.order, &snapshot.commits, &snapshot.extra_parents)
        };
        if head_row > Self::MAX_ROWS {
            return Self { column: 0, color: 0, head_row, head_column: 0, is_apart: true };
        }
        Self::beside(&rows_in(0..head_row + 1))
    }

    /// Finds a column that nothing uses in the rows down to the one of HEAD, the last one.
    fn beside(rows: &[RowGraph]) -> Self {
        let (head, above) = rows.split_last().map_or((None, rows), |(head, above)| (Some(head), above));
        let (head_column, color): (u16, u16) = head.map_or((0, 0), |head| (head.column, head.color));
        let nodes = above.iter().map(|row| row.column);
        let ends = above.iter().flat_map(|row| &row.incoming).map(|edge| edge.to);
        let starts = rows.iter().flat_map(|row| &row.incoming).map(|edge| edge.from);
        let used: FxHashSet<u16> = nodes.chain(ends).chain(starts).collect();
        let column: u16 =
            [head_column].into_iter().chain(0..=u16::MAX).find(|column| !used.contains(column)).unwrap_or_default();
        Self { column, color, head_row: above.len(), head_column, is_apart: false }
    }

    /// Lane that its line reaches in the row of a commit, or in its own.
    pub fn lane(&self, row: Option<usize>) -> f32 {
        let (column, middle): (f32, f32) =
            (f32::from(self.column), f32::from(self.column + self.head_column) / 2.);
        match row {
            Some(row) if row > self.head_row || self.is_apart => 0.,
            Some(row) if row == self.head_row => middle,
            Some(row) if row + 1 == self.head_row => column.max(middle),
            Some(_) => column,
            None if self.head_row == 0 => column.max(middle),
            None => column,
        }
    }

    /// `origin` is the one of the commits, one row under the one of the list.
    fn paint(&self, origin: Point<Pixels>, visible: &Range<usize>, window: &mut Window) {
        const DASH: f32 = 3.;
        let color: Hsla = lane_color(self.color);
        let node: Point<Pixels> = center(origin - point(px(0.), ROW_HEIGHT), 0, self.column);
        let last: usize = if self.is_apart { 0 } else { self.head_row.min(visible.end) };
        // rows count from its own
        for row in visible.start.saturating_sub(1)..=last {
            let from: Point<Pixels> = node + point(px(0.), ROW_HEIGHT * row as f32);
            let is_end: bool = row == self.head_row && !self.is_apart;
            let to: Point<Pixels> =
                if is_end { center(origin, self.head_row, self.head_column) } else { from + point(px(0.), ROW_HEIGHT) };
            if from.x == to.x {
                let count: usize = (f32::from(ROW_HEIGHT) / (2. * DASH)) as usize;
                let step: Pixels = ROW_HEIGHT / count as f32;
                for dash in 0..count {
                    let top: Point<Pixels> = from + point(px(-LINE_WIDTH / 2.), step * dash as f32 + px(DASH / 2.));
                    window.paint_quad(fill(Bounds::new(top, size(px(LINE_WIDTH), px(DASH))), color));
                }
                continue;
            }
            let mut line: PathBuilder = PathBuilder::stroke(px(LINE_WIDTH)).dash_array(&[px(DASH), px(DASH)]);
            line.move_to(from);
            line.line_to(to);
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        }
        if visible.start == 0 {
            paint_ring(node, color, window);
        }
    }
}

/// Paints the whole visible graph at once, above the rows.
pub struct GraphDecoration {
    pub snapshot: Snapshot,
    /// Matching rows of a filtered log: only their nodes are drawn.
    pub filtered: Option<Arc<Vec<u32>>>,
    pub head_row: Option<usize>,
    /// Shown in the first row, above the commits.
    pub uncommitted: Option<Uncommitted>,
}

impl UniformListDecoration for GraphDecoration {
    fn compute(
        &self,
        visible_range: Range<usize>,
        list: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        _item_height: Pixels,
        _item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let head_row: Option<usize> = self.head_row;
        // the list has already moved these bounds by the scroll offset
        let origin: Point<Pixels> = list.origin;
        if let Some(filtered) = &self.filtered {
            let nodes: Vec<(usize, u16, bool)> = visible_range
                .filter_map(|visible| {
                    let row: usize = *filtered.get(visible)? as usize;
                    let is_head: bool = head_row == Some(row);
                    let graph: Vec<RowGraph> = self.snapshot.graph.rows(
                        row..row + 1,
                        &self.snapshot.order,
                        &self.snapshot.commits,
                        &self.snapshot.extra_parents,
                    );
                    Some((visible, graph.first()?.color, is_head))
                })
                .collect();
            return canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    for (row, color, is_head) in nodes {
                        paint_node(origin, row, 0, lane_color(color), is_head, window);
                    }
                },
            )
            .size_full()
            .into_any_element();
        }

        let uncommitted: Option<Uncommitted> = self.uncommitted;
        let shift: usize = usize::from(uncommitted.is_some());
        let commits: Range<usize> = visible_range.start.saturating_sub(shift)..visible_range.end.saturating_sub(shift);
        let commits_origin: Point<Pixels> = origin + point(px(0.), ROW_HEIGHT * shift as f32);
        let (start, rows) = rows_around(&self.snapshot, &commits);
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let clip: Bounds<Pixels> = Bounds::new(
                    origin - scroll_offset,
                    size(text_offset(f32::from(MAX_LANES)) - px(4.), list.size.height),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                    paint_edges(commits_origin, start, &rows, window);
                    if let Some(uncommitted) = uncommitted {
                        uncommitted.paint(commits_origin, &visible_range, window);
                    }
                    for (index, row) in rows.iter().enumerate() {
                        let row_index: usize = start + index;
                        // the changes are what the user is on
                        let is_head: bool = head_row == Some(row_index) && uncommitted.is_none();
                        paint_node(commits_origin, row_index, row.column, lane_color(row.color), is_head, window);
                    }
                });
            },
        )
        .size_full()
        .into_any_element()
    }
}

fn center(origin: Point<Pixels>, row: usize, column: u16) -> Point<Pixels> {
    origin
        + point(
            px(LEFT_MARGIN + f32::from(column) * LANE_WIDTH),
            ROW_HEIGHT * row as f32 + ROW_HEIGHT * 0.5,
        )
}

fn paint_edges(origin: Point<Pixels>, start: usize, rows: &[RowGraph], window: &mut Window) {
    let mut diagonals: Vec<(u16, PathBuilder)> = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(1) {
        let row_index: usize = start + index;
        for edge in &row.incoming {
            let from: Point<Pixels> = center(origin, row_index - 1, edge.from);
            let to: Point<Pixels> = center(origin, row_index, edge.to);
            if edge.from == edge.to {
                let line: Bounds<Pixels> =
                    Bounds::new(from - point(px(LINE_WIDTH / 2.), px(0.)), size(px(LINE_WIDTH), ROW_HEIGHT));
                window.paint_quad(fill(line, lane_color(edge.color)));
                continue;
            }
            let position: usize = match diagonals.iter().position(|(color, _)| *color == edge.color) {
                Some(position) => position,
                None => {
                    diagonals.push((edge.color, PathBuilder::stroke(px(LINE_WIDTH))));
                    diagonals.len() - 1
                }
            };
            let builder: &mut PathBuilder = &mut diagonals[position].1;
            builder.move_to(from);
            builder.line_to(to);
        }
    }
    for (color, builder) in diagonals {
        if let Ok(path) = builder.build() {
            window.paint_path(path, lane_color(color));
        }
    }
}

fn paint_node(origin: Point<Pixels>, row: usize, column: u16, color: Hsla, is_head: bool, window: &mut Window) {
    let center: Point<Pixels> = center(origin, row, column);
    if is_head {
        paint_ring(center, color, window);
    }
    paint_disc(center, NODE_RADIUS, color, window);
}

pub fn paint_disc(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    paint_circle(center, radius, color, 0., color, window);
}

/// Tells where the user is.
pub fn paint_ring(center: Point<Pixels>, color: Hsla, window: &mut Window) {
    paint_circle(center, RING_RADIUS, rgb(WINDOW).into(), LINE_WIDTH, color, window);
}

/// Whole pixels of the screen, or a side would be thinner than the others.
fn paint_circle(
    center: Point<Pixels>,
    radius: f32,
    background: Hsla,
    border: f32,
    border_color: Hsla,
    window: &mut Window,
) {
    let scale: f32 = window.scale_factor();
    let snap = |length: Pixels| px((f32::from(length) * scale).round() / scale);
    let (radius, border): (Pixels, Pixels) = (snap(px(radius)), snap(px(border)));
    let corner: Point<Pixels> = point(snap(center.x) - radius, snap(center.y) - radius);
    let bounds: Bounds<Pixels> = Bounds::new(corner, size(radius * 2., radius * 2.));
    window.paint_quad(quad(bounds, radius, background, border, border_color, BorderStyle::Solid));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(column: u16, edges: &[(u16, u16)]) -> RowGraph {
        let incoming = edges.iter().map(|&(from, to)| Edge { from, to, color: 0 }).collect();
        RowGraph { column, color: 0, incoming }
    }

    #[test]
    fn text_starts_after_every_edge_of_its_row() {
        let rows: [RowGraph; 4] =
            [row(0, &[]), row(1, &[(0, 0), (0, 3)]), row(0, &[(0, 0), (3, 1), (1, 0)]), row(0, &[(0, 0), (1, 0)])];
        let lanes: Vec<f32> = (0..rows.len()).map(|index| last_lane(&rows, index)).collect();
        assert_eq!(lanes, [1.5, 3., 2., 0.5]);
    }

    #[test]
    fn changes_go_down_to_their_commit_along_a_free_column() {
        // the first commit is HEAD
        assert_eq!(Uncommitted::beside(&[row(1, &[])]).column, 1);
        // the column of HEAD is free above it
        assert_eq!(Uncommitted::beside(&[row(1, &[]), row(1, &[(1, 1)]), row(0, &[(1, 1)])]).column, 0);
        // the commits above HEAD come from it
        let behind: Uncommitted = Uncommitted::beside(&[row(0, &[]), row(0, &[(0, 0)]), row(0, &[(0, 0)])]);
        assert_eq!((behind.column, behind.head_column, behind.head_row), (1, 0, 2));
        assert_eq!([None, Some(0), Some(1), Some(2), Some(3)].map(|row| behind.lane(row)), [1., 1., 1., 0.5, 0.]);
    }
}
