use super::log::{Commit, NO_COMMIT};
use smallvec::SmallVec;

pub const CHECKPOINT_INTERVAL: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lane {
    target: u32,
    color: u16,
    /// Column of the lane on the row that created or last crossed it.
    from: u16,
    /// Reserved for the main branch, not drawn until something reaches it.
    hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: u16,
    pub to: u16,
    pub color: u16,
}

/// Graph data for one row. `incoming` joins the previous row to this one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowGraph {
    pub column: u16,
    pub color: u16,
    pub incoming: SmallVec<Edge, 6>,
}

impl RowGraph {
    pub fn width(&self) -> u16 {
        let widest: u16 = self
            .incoming
            .iter()
            .map(|edge| edge.from.max(edge.to))
            .max()
            .unwrap_or(0);
        widest.max(self.column) + 1
    }
}

#[derive(Clone, Debug, Default)]
struct LaneState {
    lanes: Vec<Option<Lane>>,
    /// Merge edges joining a lane that already exists: (from, lane, color).
    joins: SmallVec<Edge, 2>,
    next_color: u16,
}

impl LaneState {
    fn allocate(&mut self, lane: Lane) -> usize {
        match self.lanes.iter().position(Option::is_none) {
            Some(free) => {
                self.lanes[free] = Some(lane);
                free
            }
            None => {
                self.lanes.push(Some(lane));
                self.lanes.len() - 1
            }
        }
    }

    fn new_color(&mut self) -> u16 {
        let color: u16 = self.next_color;
        self.next_color = self.next_color.wrapping_add(1);
        color
    }

    fn advance(&mut self, commit: u32, parents: &[u32], out: Option<&mut RowGraph>) {
        let existing: Option<usize> = self
            .lanes
            .iter()
            .position(|lane| lane.is_some_and(|lane| lane.target == commit));
        let column: usize = match existing {
            Some(column) => column,
            None => {
                let color: u16 = self.new_color();
                self.allocate(Lane { target: commit, color, from: 0, hidden: true })
            }
        };
        let color: u16 = self.lanes[column].map_or(0, |lane| lane.color);

        if let Some(row) = out {
            row.column = column as u16;
            row.color = color;
            row.incoming.clear();
            for (slot, lane) in self.lanes.iter().enumerate() {
                let Some(lane) = lane else { continue };
                if lane.hidden { continue; }
                let to: usize = if lane.target == commit { column } else { slot };
                row.incoming.push(Edge { from: lane.from, to: to as u16, color: lane.color });
            }
            for join in &self.joins {
                let ends_here: bool =
                    self.lanes[join.to as usize].is_some_and(|lane| lane.target == commit);
                let to: u16 = if ends_here { column as u16 } else { join.to };
                row.incoming.push(Edge { to, ..*join });
            }
        }

        self.joins.clear();
        for (slot, lane) in self.lanes.iter_mut().enumerate() {
            if lane.is_some_and(|lane| lane.target == commit) {
                *lane = None;
            } else if let Some(lane) = lane {
                lane.from = slot as u16;
            }
        }

        let from: u16 = column as u16;
        let mut parents = parents.iter().copied().filter(|&parent| parent != NO_COMMIT);
        if let Some(first) = parents.next() {
            self.lanes[column] = Some(Lane { target: first, color, from, hidden: false });
        }
        for parent in parents {
            let joined: Option<usize> = self
                .lanes
                .iter()
                .position(|lane| lane.is_some_and(|lane| lane.target == parent && !lane.hidden));
            match joined {
                Some(slot) => {
                    let color: u16 = self.lanes[slot].map_or(0, |lane| lane.color);
                    self.joins.push(Edge { from, to: slot as u16, color });
                }
                None => {
                    let color: u16 = self.new_color();
                    self.allocate(Lane { target: parent, color, from, hidden: false });
                }
            }
        }
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
    }
}

/// Lane layout stored as sparse checkpoints; rows are rebuilt on demand.
#[derive(Clone, Debug, Default)]
pub struct Graph {
    checkpoints: Vec<LaneState>,
}

impl Graph {
    pub fn build(order: &[u32], commits: &[Commit], extra: &super::log::ExtraParents, main: Option<u32>) -> Self {
        let mut state: LaneState = LaneState::default();
        let main_color: u16 = state.new_color();
        if let Some(main) = main {
            state.allocate(Lane { target: main, color: main_color, from: 0, hidden: true });
        }
        let mut checkpoints: Vec<LaneState> = Vec::with_capacity(order.len() / CHECKPOINT_INTERVAL + 1);
        for (row, &commit) in order.iter().enumerate() {
            if row % CHECKPOINT_INTERVAL == 0 {
                checkpoints.push(state.clone());
            }
            state.advance(commit, commits[commit as usize].parents(extra), None);
        }
        Self { checkpoints }
    }

    pub fn rows(
        &self,
        range: std::ops::Range<usize>,
        order: &[u32],
        commits: &[Commit],
        extra: &super::log::ExtraParents,
    ) -> Vec<RowGraph> {
        let end: usize = range.end.min(order.len());
        if range.start >= end { return Vec::new(); }
        let checkpoint: usize = range.start / CHECKPOINT_INTERVAL;
        let mut state: LaneState = self.checkpoints[checkpoint].clone();
        let mut rows: Vec<RowGraph> = Vec::with_capacity(end - range.start);
        for row in checkpoint * CHECKPOINT_INTERVAL..end {
            let commit: u32 = order[row];
            let parents: &[u32] = commits[commit as usize].parents(extra);
            if row < range.start {
                state.advance(commit, parents, None);
            } else {
                let mut graph: RowGraph = RowGraph::default();
                state.advance(commit, parents, Some(&mut graph));
                rows.push(graph);
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::log::ExtraParents;

    fn rows(parents: &[&[u32]], main: Option<u32>) -> Vec<RowGraph> {
        let mut extra: ExtraParents = ExtraParents::default();
        let commits: Vec<Commit> = parents
            .iter()
            .enumerate()
            .map(|(index, parents)| Commit::for_test(index as u32, parents, &mut extra))
            .collect();
        let order: Vec<u32> = (0..commits.len() as u32).collect();
        let graph: Graph = Graph::build(&order, &commits, &extra, main);
        graph.rows(0..order.len(), &order, &commits, &extra)
    }

    #[test]
    fn linear_history_stays_in_one_lane() {
        let rows: Vec<RowGraph> = rows(&[&[1], &[2], &[]], Some(0));
        assert!(rows.iter().all(|row| row.column == 0 && row.width() == 1));
        assert!(rows[0].incoming.is_empty());
        assert_eq!(rows[2].incoming.len(), 1);
    }

    #[test]
    fn merge_opens_a_lane_and_closes_it_on_the_fork_point() {
        // 0 merges 1 into main; 1 -> 2 -> 3, 0 -> 3
        let rows: Vec<RowGraph> = rows(&[&[3, 1], &[2], &[3], &[]], Some(0));
        assert_eq!(rows.iter().map(|row| row.column).collect::<Vec<u16>>(), [0, 1, 1, 0]);
        let opening: &Edge = &rows[1].incoming[1];
        assert_eq!((opening.from, opening.to), (0, 1));
        assert!(rows[3].incoming.iter().any(|edge| edge.from == 1 && edge.to == 0));
    }

    #[test]
    fn main_keeps_the_first_column_when_a_newer_branch_exists() {
        let rows: Vec<RowGraph> = rows(&[&[2], &[2], &[]], Some(1));
        assert_eq!(rows.iter().map(|row| row.column).collect::<Vec<u16>>(), [1, 0, 0]);
        assert!(rows[0].incoming.is_empty());
        assert_eq!(rows[1].incoming.len(), 1);
    }

    #[test]
    fn octopus_merge_reaches_every_parent() {
        let rows: Vec<RowGraph> = rows(&[&[4, 1, 2, 3], &[4], &[4], &[4], &[]], Some(0));
        assert_eq!(rows[1].incoming.len(), 4);
        assert_eq!(rows[4].incoming.len(), 4);
        assert!(rows[4].incoming.iter().all(|edge| edge.to == 0));
    }

    #[test]
    fn rows_do_not_depend_on_the_requested_window() {
        let count: u32 = 1000;
        let parents: Vec<Vec<u32>> = (0..count)
            .map(|index| match index {
                _ if index + 7 >= count => Vec::new(),
                _ if index % 5 == 0 => vec![index + 1, index + 7],
                _ => vec![index + 1],
            })
            .collect();
        let mut extra: ExtraParents = ExtraParents::default();
        let commits: Vec<Commit> = parents
            .iter()
            .enumerate()
            .map(|(index, parents)| Commit::for_test(index as u32, parents, &mut extra))
            .collect();
        let order: Vec<u32> = (0..count).collect();
        let graph: Graph = Graph::build(&order, &commits, &extra, Some(0));
        let all: Vec<RowGraph> = graph.rows(0..1000, &order, &commits, &extra);
        assert_eq!(graph.rows(510..530, &order, &commits, &extra), all[510..530]);
    }
}
