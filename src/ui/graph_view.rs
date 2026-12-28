use super::theme::{ROW_HEIGHT, WINDOW, lane_color};
use gpui::{
    AnyElement, App, Bounds, Hsla, IntoElement as _, PathBuilder, Pixels, Point, Styled as _, UniformListDecoration,
    Window, canvas, fill, point, px, rgb, size,
};
use mx_git_viewer::git::graph::{Edge, RowGraph};
use mx_git_viewer::git::log::Snapshot;
use std::ops::Range;
use std::sync::Arc;

const LANE_WIDTH: f32 = 15.;
const LEFT_MARGIN: f32 = 15.;
const NODE_RADIUS: f32 = 4.;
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

/// Paints the whole visible graph at once, above the rows.
pub struct GraphDecoration {
    pub snapshot: Snapshot,
    /// Matching rows of a filtered log: only their nodes are drawn.
    pub filtered: Option<Arc<Vec<u32>>>,
    pub head_row: Option<usize>,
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
            let nodes: Vec<(usize, u16)> = visible_range
                .filter_map(|visible| {
                    let row: usize = *filtered.get(visible)? as usize;
                    let graph: Vec<RowGraph> = self.snapshot.graph.rows(
                        row..row + 1,
                        &self.snapshot.order,
                        &self.snapshot.commits,
                        &self.snapshot.extra_parents,
                    );
                    Some((visible, graph.first()?.color))
                })
                .collect();
            return canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    for (row, color) in nodes {
                        paint_node(origin, row, 0, lane_color(color), false, window);
                    }
                },
            )
            .size_full()
            .into_any_element();
        }

        let (start, rows) = rows_around(&self.snapshot, &visible_range);
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let clip: Bounds<Pixels> = Bounds::new(
                    origin - scroll_offset,
                    size(text_offset(f32::from(MAX_LANES)) - px(4.), list.size.height),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                    paint_edges(origin, start, &rows, window);
                    for (index, row) in rows.iter().enumerate() {
                        let row_index: usize = start + index;
                        paint_node(origin, row_index, row.column, lane_color(row.color), head_row == Some(row_index), window);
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
    let mut disc = |radius: f32, color: Hsla| {
        let bounds: Bounds<Pixels> =
            Bounds::new(center - point(px(radius), px(radius)), size(px(radius * 2.), px(radius * 2.)));
        window.paint_quad(fill(bounds, color).corner_radii(px(radius)));
    };
    if is_head {
        disc(NODE_RADIUS + 3., color);
        disc(NODE_RADIUS + 1.5, rgb(WINDOW).into());
    }
    disc(NODE_RADIUS, color);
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
}
