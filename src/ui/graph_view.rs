use super::theme::{ROW_HEIGHT, WINDOW, lane_color};
use gpui::{
    AnyElement, App, Bounds, Hsla, IntoElement as _, PathBuilder, Pixels, Point, Styled as _, UniformListDecoration,
    Window, canvas, fill, point, px, rgb, size,
};
use mx_git_viewer::git::graph::RowGraph;
use mx_git_viewer::git::log::Snapshot;
use std::ops::Range;
use std::sync::Arc;

const LANE_WIDTH: f32 = 15.;
const LEFT_MARGIN: f32 = 15.;
const NODE_RADIUS: f32 = 4.;
const LINE_WIDTH: f32 = 1.5;
/// Wider graphs are clipped so that subjects stay readable.
const MAX_LANES: u16 = 14;

pub fn text_offset(width: u16) -> Pixels {
    px(LEFT_MARGIN + f32::from(width.clamp(1, MAX_LANES)) * LANE_WIDTH - 2.)
}

/// Graph rows around a window, padded so that joining edges are known.
pub fn rows_around(snapshot: &Snapshot, range: &Range<usize>) -> (usize, Vec<RowGraph>) {
    let start: usize = range.start.saturating_sub(1);
    let rows: Vec<RowGraph> =
        snapshot.graph.rows(start..range.end + 1, &snapshot.order, &snapshot.commits, &snapshot.extra_parents);
    (start, rows)
}

/// Widest graph touching a row, so that no edge crosses its text.
pub fn width_at(rows: &[RowGraph], index: usize) -> u16 {
    let first: usize = index.saturating_sub(1);
    let last: usize = (index + 2).min(rows.len());
    rows[first.min(last)..last].iter().map(RowGraph::width).max().unwrap_or(1)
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
        _bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        _item_height: Pixels,
        _item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let head_row: Option<usize> = self.head_row;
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
                move |bounds, (), window, _| {
                    let origin: Point<Pixels> = bounds.origin + point(px(0.), scroll_offset.y);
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
            move |bounds, (), window, _| {
                let origin: Point<Pixels> = bounds.origin + point(px(0.), scroll_offset.y);
                let clip: Bounds<Pixels> =
                    Bounds::new(bounds.origin, size(text_offset(MAX_LANES) - px(4.), bounds.size.height));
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
