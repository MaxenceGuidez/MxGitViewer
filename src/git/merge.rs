//! Resolution of a file in conflict: both versions, and the result between them.
//!
//! The file on the disk stays the only record. A conflict without an answer is there between the markers of Git, as it
//! would be without this application, and shows what both sides started from in the result.

use super::command;
use super::contents::Version;
use super::line_changes::{self, LineChange};
use super::status::Operation;
use crate::filesystem::text::{self, TextFile};
use anyhow::Result;
use gix::ObjectId;
use gix::diff::blob::Algorithm;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;
use std::path::Path;

/// Texts of the result that an undo can come back to.
const MAX_SEEN: usize = 2_000;

/// What a file in conflict has to choose from.
pub enum Reading {
    /// Three texts, and the file on the disk.
    Texts(Box<Merge>, TextFile),
    /// One of the sides deleted the file.
    Deleted { by_yours: bool },
    /// Whole versions are the only choice.
    NotText,
}

/// What goes in place of a conflict. Sides are in the order of their lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Open,
    /// The lines that both sides started from.
    Kept,
    Yours,
    Theirs,
    YoursThenTheirs,
    TheirsThenYours,
    /// Written by hand.
    Edited,
}

impl Answer {
    /// Whether the lines of a side are part of it, 0 for yours.
    pub fn has(self, side: usize) -> bool {
        match self {
            Self::Yours => side == 0,
            Self::Theirs => side == 1,
            Self::YoursThenTheirs | Self::TheirsThenYours => true,
            Self::Open | Self::Kept | Self::Edited => false,
        }
    }

    /// Same one with a side, after the other if it was there.
    pub fn with(self, side: usize) -> Self {
        match (self, side) {
            (Self::Theirs, 0) => Self::TheirsThenYours,
            (Self::Yours, 1) => Self::YoursThenTheirs,
            (_, 0) => Self::Yours,
            _ => Self::Theirs,
        }
    }
}

/// Where a conflict is in the result.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    lines: Range<usize>,
    /// Answered, even with the lines that were there.
    is_settled: bool,
}

#[derive(Clone, Debug)]
struct Conflict {
    /// Its lines in yours, then in theirs.
    sides: [Range<usize>; 2],
    base: Vec<String>,
    /// Lines of the disk, with the markers.
    marked: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Merge {
    /// Common ancestor, yours, theirs.
    ids: [Option<ObjectId>; 3],
    /// What yours and theirs are, when it is known.
    pub titles: [String; 2],
    base: String,
    sides: [String; 2],
    /// Git writes yours after theirs.
    is_swapped: bool,
    conflicts: Vec<Conflict>,
    places: Vec<Place>,
    /// Text that the places are for.
    result: String,
    /// Places in every text that was there, for the undo.
    seen: FxHashMap<u64, Vec<Place>>,
}

/// Lines that face each other: yours, the result, theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub lines: [Range<usize>; 3],
    pub kind: BlockKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Same,
    /// Side whose lines are in the result while the other has others, 0 for yours. None when they were written by hand.
    Changed(Option<usize>),
    /// Rank of the conflict.
    Conflict(usize),
}

/// Part of a text with markers. Lines are counted from zero.
#[derive(Debug, PartialEq, Eq)]
struct Hunk {
    whole: Range<usize>,
    /// In the order of Git: ours, then theirs.
    sides: [Range<usize>; 2],
    base: Option<Range<usize>>,
}

fn plain(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn split(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

fn is_same(left: &[&str], right: &[&str]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(left, right)| plain(left) == plain(right))
}

fn compare(before: &[&str], after: &[&str]) -> Vec<LineChange> {
    line_changes::compare(before.iter().copied().map(plain), after.iter().copied().map(plain), Algorithm::Histogram)
}

/// What follows a marker, or none when the line is not one.
fn label<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let rest: &str = plain(line).strip_prefix(marker)?;
    if rest.is_empty() { Some(rest) } else { rest.strip_prefix(' ') }
}

fn hunks_of(lines: &[&str]) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut start: Option<usize> = None;
    let (mut base, mut middle): (Option<usize>, Option<usize>) = (None, None);
    for (index, line) in lines.iter().enumerate() {
        if label(line, "<<<<<<<").is_some() {
            (start, base, middle) = (Some(index), None, None);
        } else if start.is_some() && middle.is_none() && base.is_none() && label(line, "|||||||").is_some() {
            base = Some(index);
        } else if start.is_some() && middle.is_none() && plain(line) == "=======" {
            middle = Some(index);
        } else if let (Some(first), Some(separator)) = (start, middle)
            && label(line, ">>>>>>>").is_some()
        {
            hunks.push(Hunk {
                whole: first..index + 1,
                sides: [first + 1..base.unwrap_or(separator), separator + 1..index],
                base: base.map(|base| base + 1..separator),
            });
            start = None;
        }
    }
    hunks
}

/// Lines that these ones become through some changes.
fn carry(changes: &[LineChange], lines: &Range<usize>) -> Range<usize> {
    let (mut start, mut end): (usize, usize) = (lines.start, lines.end);
    for LineChange { before, after } in changes {
        if before.end <= lines.start {
            start = lines.start - before.end + after.end;
        } else if before.start < lines.start {
            start = after.start;
        }
        if before.start < lines.end {
            end = if before.end <= lines.end { lines.end - before.end + after.end } else { after.end };
        }
    }
    start.min(end)..start.max(end)
}

/// Place of some lines in a text, the nearest to a guess.
fn locate(wanted: &[&str], text: &[&str], from: usize, guess: Range<usize>) -> Range<usize> {
    let guess: Range<usize> = guess.start.max(from)..guess.end.max(from);
    if wanted.is_empty() || is_same(wanted, &text[guess.clone()]) { return guess; }
    (from..(text.len() + 1).saturating_sub(wanted.len()))
        .filter(|start| is_same(wanted, &text[*start..start + wanted.len()]))
        .min_by_key(|start| start.abs_diff(guess.start))
        .map_or(guess, |start| start..start + wanted.len())
}

/// Lines `place` once the ones of `old` are replaced by `count` others, and whether it is changed itself.
fn follow_edit(place: &Range<usize>, old: &Range<usize>, count: usize) -> (Range<usize>, bool) {
    let after = |line: usize| line - old.len() + count;
    let is_inserted_there: bool = old.is_empty() && place.is_empty();
    if old.end < place.start || old.end == place.start && !is_inserted_there {
        return (after(place.start)..after(place.end), false);
    }
    if old.start >= place.end && !(is_inserted_there && old.start == place.end) { return (place.clone(), false); }
    let start: usize = if old.start < place.start { old.start + count } else { place.start };
    let end: usize = if old.end > place.end { old.start + count } else { after(place.end) };
    (start..end.max(start), true)
}

/// Lines that differ between two texts, as few as it takes.
fn edited_lines(old: &[&str], new: &[&str]) -> (Range<usize>, usize) {
    let start: usize = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let end: usize = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(old, new)| old == new).count();
    (start..old.len() - end, new.len() - end - start)
}

fn hash_of(text: &str) -> u64 {
    let mut hasher: FxHasher = FxHasher::default();
    text.hash(&mut hasher);
    hasher.finish()
}

fn owned(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

impl Merge {
    /// `disk` is the file as Git left it, or with fewer conflicts.
    pub fn new(base: String, sides: [String; 2], is_swapped: bool, disk: &str) -> Self {
        let mut merge: Self = Self {
            ids: [None; 3],
            titles: Default::default(),
            base,
            sides,
            is_swapped,
            conflicts: Vec::new(),
            places: Vec::new(),
            result: String::new(),
            seen: FxHashMap::default(),
        };
        merge.follow_disk(disk);
        merge
    }

    /// Starts again from what the disk has. Returns the result to show.
    pub fn follow_disk(&mut self, disk: &str) -> &str {
        let lines: Vec<&str> = split(disk);
        let hunks: Vec<Hunk> = hunks_of(&lines);
        let base: Vec<&str> = split(&self.base);
        let sides: [Vec<&str>; 2] = self.sides.each_ref().map(|side| split(side));
        // the side of every hunk, without the markers
        let ranges: [Vec<Range<usize>>; 2] = [0, 1].map(|side| {
            let rank: usize = if self.is_swapped { 1 - side } else { side };
            let mut alone: Vec<&str> = Vec::new();
            let mut done: usize = 0;
            let mut places: Vec<Range<usize>> = Vec::new();
            for hunk in &hunks {
                alone.extend(&lines[done..hunk.whole.start]);
                let start: usize = alone.len();
                alone.extend(&lines[hunk.sides[rank].clone()]);
                places.push(start..alone.len());
                done = hunk.whole.end;
            }
            alone.extend(&lines[done..]);
            let changes: Vec<LineChange> = compare(&alone, &sides[side]);
            let mut from: usize = 0;
            let mut located: Vec<Range<usize>> = Vec::new();
            for place in places {
                let guess: Range<usize> = carry(&changes, &place);
                let place: Range<usize> = locate(&alone[place], &sides[side], from, guess);
                from = place.end;
                located.push(place);
            }
            located
        });
        let to_base: [Vec<LineChange>; 2] = sides.each_ref().map(|side| compare(side, &base));
        let mut conflicts: Vec<Conflict> = Vec::new();
        let mut places: Vec<Place> = Vec::new();
        let mut result: Vec<&str> = Vec::new();
        let (mut done, mut base_done): (usize, usize) = (0, 0);
        for (index, hunk) in hunks.iter().enumerate() {
            let sides: [Range<usize>; 2] = [ranges[0][index].clone(), ranges[1][index].clone()];
            let common: &[&str] = match &hunk.base {
                Some(lines_of_base) => &lines[lines_of_base.clone()],
                None if self.base.is_empty() => &[],
                None => {
                    let [yours, theirs] = [0, 1].map(|side| carry(&to_base[side], &sides[side]));
                    let start: usize = yours.start.min(theirs.start).max(base_done);
                    let end: usize = yours.end.max(theirs.end).max(start);
                    base_done = end;
                    &base[start..end]
                }
            };
            result.extend(&lines[done..hunk.whole.start]);
            let start: usize = result.len();
            result.extend(common);
            places.push(Place { lines: start..result.len(), is_settled: false });
            conflicts.push(Conflict { sides, base: owned(common), marked: owned(&lines[hunk.whole.clone()]) });
            done = hunk.whole.end;
        }
        result.extend(&lines[done..]);
        let result: String = result.join("\n");
        self.conflicts = conflicts;
        self.places = places;
        self.result = result;
        self.seen.clear();
        self.remember();
        &self.result
    }

    fn remember(&mut self) {
        if self.seen.len() >= MAX_SEEN {
            self.seen.clear();
        }
        self.seen.insert(hash_of(&self.result), self.places.clone());
    }

    /// Takes the result as the user edits it.
    pub fn follow(&mut self, text: &str) {
        if self.result == text { return; }
        match self.seen.get(&hash_of(text)) {
            Some(places) => self.places = places.clone(),
            None => {
                let (old, count): (Range<usize>, usize) = edited_lines(&split(&self.result), &split(text));
                for place in &mut self.places {
                    let (lines, is_changed): (Range<usize>, bool) = follow_edit(&place.lines, &old, count);
                    *place = Place { lines, is_settled: place.is_settled && !is_changed };
                }
            }
        }
        self.result = text.to_owned();
        self.remember();
    }

    /// Whether both are about the same versions.
    pub fn is_same(&self, other: &Self) -> bool {
        self.ids == other.ids && self.is_swapped == other.is_swapped
    }

    pub fn result(&self) -> &str {
        &self.result
    }

    /// Text of yours, 0, or of theirs.
    pub fn side(&self, side: usize) -> &str {
        &self.sides[side]
    }

    pub fn count(&self) -> usize {
        self.conflicts.len()
    }

    /// How many conflicts have no answer.
    pub fn open(&self) -> usize {
        (0..self.count()).filter(|index| self.answer(*index) == Answer::Open).count()
    }

    pub fn answer(&self, index: usize) -> Answer {
        self.answer_in(&split(&self.result), index)
    }

    fn answer_in(&self, result: &[&str], index: usize) -> Answer {
        let Place { lines, is_settled } = &self.places[index];
        // edits that the places could not follow
        let lines: &[&str] = result.get(lines.clone()).unwrap_or_default();
        let is = |answer: Answer| is_same(lines, &self.lines_of(index, answer));
        if is(Answer::Kept) { return if *is_settled { Answer::Kept } else { Answer::Open }; }
        [Answer::Yours, Answer::Theirs, Answer::YoursThenTheirs, Answer::TheirsThenYours]
            .into_iter()
            .find(|answer| is(*answer))
            .unwrap_or(Answer::Edited)
    }

    /// Whether both sides started from nothing there.
    pub fn is_base_empty(&self, index: usize) -> bool {
        self.conflicts[index].base.is_empty()
    }

    fn lines_of(&self, index: usize, answer: Answer) -> Vec<&str> {
        let conflict: &Conflict = &self.conflicts[index];
        let side = |side: usize| self.sides[side].split('\n').skip(conflict.sides[side].start).take(conflict.sides[side].len());
        match answer {
            Answer::Open | Answer::Kept | Answer::Edited => conflict.base.iter().map(String::as_str).collect(),
            Answer::Yours => side(0).collect(),
            Answer::Theirs => side(1).collect(),
            Answer::YoursThenTheirs => side(0).chain(side(1)).collect(),
            Answer::TheirsThenYours => side(1).chain(side(0)).collect(),
        }
    }

    /// Result once these conflicts have an answer. `follow` expects it next, even when it is the same.
    pub fn resolve(&mut self, indexes: &[usize], answer: Answer) -> String {
        let old: Vec<&str> = split(&self.result);
        let mut lines: Vec<&str> = Vec::with_capacity(old.len());
        let mut places: Vec<Place> = Vec::with_capacity(self.places.len());
        let mut done: usize = 0;
        for (index, place) in self.places.iter().enumerate() {
            // two of them can only share lines after edits that they could not follow
            let from: usize = place.lines.start.max(done);
            let until: usize = place.lines.end.max(from);
            lines.extend(&old[done..from]);
            let start: usize = lines.len();
            let is_answered: bool = indexes.contains(&index);
            if is_answered {
                lines.extend(self.lines_of(index, answer));
            } else {
                lines.extend(&old[from..until]);
            }
            let is_settled: bool = if is_answered { answer != Answer::Open } else { place.is_settled };
            places.push(Place { lines: start..lines.len(), is_settled });
            done = until;
        }
        lines.extend(&old[done..]);
        let result: String = lines.join("\n");
        if result == self.result {
            self.places = places.clone();
        }
        self.seen.insert(hash_of(&result), places);
        result
    }

    /// Conflicts without an answer.
    pub fn open_ones(&self) -> Vec<usize> {
        let result: Vec<&str> = split(&self.result);
        (0..self.count()).filter(|index| self.answer_in(&result, *index) == Answer::Open).collect()
    }

    /// What goes on the disk: conflicts without an answer keep their markers.
    pub fn disk(&self) -> String {
        let result: Vec<&str> = split(&self.result);
        let mut lines: Vec<&str> = Vec::with_capacity(result.len());
        let mut done: usize = 0;
        for index in self.open_ones() {
            let Range { start, end } = self.places[index].lines;
            lines.extend(&result[done.min(start)..start]);
            lines.extend(self.conflicts[index].marked.iter().map(String::as_str));
            done = end;
        }
        lines.extend(&result[done..]);
        lines.join("\n")
    }

    /// Lines of the three texts, level with each other.
    pub fn blocks(&self) -> Vec<Block> {
        let texts: [Vec<&str>; 3] = [split(&self.sides[0]), split(&self.result), split(&self.sides[1])];
        let mut blocks: Vec<Block> = Vec::new();
        let mut done: [usize; 3] = [0; 3];
        for (index, (conflict, place)) in self.conflicts.iter().zip(&self.places).enumerate() {
            let lines: [Range<usize>; 3] = [conflict.sides[0].clone(), place.lines.clone(), conflict.sides[1].clone()];
            let lines: [Range<usize>; 3] = std::array::from_fn(|pane| {
                let start: usize = lines[pane].start.max(done[pane]);
                start..lines[pane].end.max(start)
            });
            align(&texts, std::array::from_fn(|pane| done[pane]..lines[pane].start), &mut blocks);
            done = lines.each_ref().map(|lines| lines.end);
            blocks.push(Block { lines, kind: BlockKind::Conflict(index) });
        }
        align(&texts, std::array::from_fn(|pane| done[pane]..texts[pane].len()), &mut blocks);
        blocks
    }
}

/// Adds the blocks of a part of the texts that has no conflict.
fn align(texts: &[Vec<&str>; 3], part: [Range<usize>; 3], blocks: &mut Vec<Block>) {
    let of = |pane: usize| &texts[pane][part[pane].clone()];
    let changes: [Vec<LineChange>; 2] = [compare(of(1), of(0)), compare(of(1), of(2))];
    let mut next: [usize; 2] = [0; 2];
    let mut done: [usize; 3] = part.each_ref().map(|lines| lines.start);
    let mut push = |lines: [Range<usize>; 3]| {
        if lines.iter().all(Range::is_empty) { return; }
        let is_like = |pane: usize| is_same(&texts[pane][lines[pane].clone()], &texts[1][lines[1].clone()]);
        let kind: BlockKind = match (is_like(0), is_like(2)) {
            (true, true) => BlockKind::Same,
            (true, false) => BlockKind::Changed(Some(0)),
            (false, true) => BlockKind::Changed(Some(1)),
            (false, false) => BlockKind::Changed(None),
        };
        blocks.push(Block { lines, kind });
    };
    loop {
        let first: Option<usize> = [0, 1].iter().filter_map(|side| changes[*side].get(next[*side])).map(|change| change.before.start).min();
        let Some(first) = first else { break };
        // changes that touch each other go together
        let mut end: usize = first;
        let mut deltas: [isize; 2] = [0; 2];
        loop {
            let mut is_done: bool = true;
            for side in [0, 1] {
                while let Some(change) = changes[side].get(next[side]).filter(|change| change.before.start <= end) {
                    end = end.max(change.before.end);
                    deltas[side] += change.after.len() as isize - change.before.len() as isize;
                    next[side] += 1;
                    is_done = false;
                }
            }
            if is_done { break; }
        }
        let same: usize = part[1].start + first - done[1];
        let start: [usize; 3] = done.map(|line| line + same);
        push(std::array::from_fn(|pane| done[pane]..start[pane]));
        let length: usize = end - first;
        let lengths: [usize; 3] =
            [length.saturating_add_signed(deltas[0]), length, length.saturating_add_signed(deltas[1])];
        let lines: [Range<usize>; 3] = std::array::from_fn(|pane| start[pane]..start[pane] + lengths[pane]);
        done = lines.each_ref().map(|lines| lines.end);
        push(lines);
    }
    push(std::array::from_fn(|pane| done[pane]..part[pane].end));
}

/// Reads a file in conflict. None when it is not in conflict anymore, or not on the disk.
pub fn read(workdir: &Path, path: &str, operation: Option<Operation>) -> Result<Option<Reading>> {
    // record: "<mode> <object> <stage>\t<path>"
    let entries: Vec<u8> = command::read(workdir, &["--literal-pathspecs", "ls-files", "--unmerged", "-z", "--", path])?;
    let entries: String = String::from_utf8_lossy(&entries).into_owned();
    let mut ids: [Option<ObjectId>; 3] = [None; 3];
    let mut are_files: bool = true;
    for entry in entries.split('\0').filter_map(|record| record.split_once('\t')).filter(|(_, name)| *name == path) {
        let mut fields = entry.0.split(' ');
        let (mode, id, stage) = (fields.next(), fields.next(), fields.next());
        are_files &= mode.is_some_and(|mode| mode.starts_with("100"));
        let rank: Option<usize> = stage.and_then(|stage| stage.parse::<usize>().ok()).filter(|stage| (1..=3).contains(stage));
        let (Some(rank), Some(id)) = (rank, id) else { continue };
        ids[rank - 1] = Some(ObjectId::from_hex(id.as_bytes())?);
    }
    // a rebase replays your commits onto the other branch, which swaps the sides
    let is_swapped: bool = operation == Some(Operation::Rebase);
    if is_swapped {
        ids.swap(1, 2);
    }
    let (yours, theirs): (ObjectId, ObjectId) = match ids {
        [None, None, None] => return Ok(None),
        [_, Some(yours), Some(theirs)] => (yours, theirs),
        [_, None, _] => return Ok(Some(Reading::Deleted { by_yours: true })),
        [_, _, None] => return Ok(Some(Reading::Deleted { by_yours: false })),
    };
    if !are_files { return Ok(Some(Reading::NotText)); }
    let Ok(content) = std::fs::read(workdir.join(path)) else { return Ok(None) };
    let text_of = |id: ObjectId| -> Result<Option<String>> {
        Ok(text::parse(&Version::Blob(id).read(workdir)?).ok().map(|file| file.text))
    };
    let base: Option<String> = ids[0].map(text_of).transpose()?.flatten();
    let (Ok(file), Some(yours), Some(theirs)) = (text::parse(&content), text_of(yours)?, text_of(theirs)?) else {
        return Ok(Some(Reading::NotText));
    };
    let mut merge: Merge = Merge::new(base.unwrap_or_default(), [yours, theirs], is_swapped, &file.text);
    merge.ids = ids;
    // only there to help
    merge.titles = titles_of(workdir, &file.text, operation).unwrap_or_default();
    Ok(Some(Reading::Texts(Box::new(merge), file)))
}

/// Names of yours and theirs: the ones of the markers, or what the operation is about once there are none left.
fn titles_of(workdir: &Path, disk: &str, operation: Option<Operation>) -> Result<[String; 2]> {
    let lines: Vec<&str> = split(disk);
    let hunk: Option<Hunk> = hunks_of(&lines).into_iter().next();
    let of = |line: Option<usize>, marker: &str| line.and_then(|line| label(lines[line], marker)).unwrap_or_default();
    let ours: &str = of(hunk.as_ref().map(|hunk| hunk.whole.start), "<<<<<<<");
    let theirs: &str = of(hunk.as_ref().map(|hunk| hunk.whole.end - 1), ">>>>>>>");
    let read = |args: &[&str]| -> Result<String> {
        Ok(String::from_utf8_lossy(&command::read(workdir, args)?).lines().next().unwrap_or_default().to_owned())
    };
    let mut titles: [String; 2] = [ours, theirs].map(str::to_owned);
    // "ours" and "theirs" are written when a conflict is started over
    if matches!(ours, "" | "HEAD" | "ours") {
        titles[0] = read(&["branch", "--show-current"])?;
        if titles[0].is_empty() {
            titles[0] = read(&["log", "-1", "--format=%h (%s)", "HEAD"])?;
        }
    }
    if matches!(theirs, "" | "theirs") {
        titles[1] = match operation {
            Some(Operation::Merge) => {
                read(&["for-each-ref", "--points-at=MERGE_HEAD", "--format=%(refname:short)", "refs/heads", "refs/remotes"])?
            }
            Some(Operation::Rebase) => read(&["log", "-1", "--format=%h (%s)", "REBASE_HEAD"])?,
            Some(Operation::CherryPick) => read(&["log", "-1", "--format=%h (%s)", "CHERRY_PICK_HEAD"])?,
            Some(Operation::Revert) => read(&["log", "-1", "--format=parent of %h (%s)", "REVERT_HEAD"])?,
            None => String::new(),
        };
    }
    if operation == Some(Operation::Rebase) {
        titles.swap(0, 1);
    }
    Ok(titles)
}

/// Puts back every conflict of a file, as the operation left it.
pub fn start_over(workdir: &Path, path: &str) -> Result<()> {
    command::run_on_paths(workdir, &["checkout", "--merge"], &[path.to_owned()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "one\ntwo\nthree\nfour\nfive\n";

    /// As git writes it.
    fn marked(yours: &str, theirs: &str) -> String {
        format!("<<<<<<< HEAD\n{yours}=======\n{theirs}>>>>>>> other\n")
    }

    /// "two" is in conflict, "five" is only changed by theirs.
    fn simple() -> (Merge, String) {
        let disk: String = format!("one\n{}three\nfour\nFIVE\n", marked("yours\n", "theirs\nmore\n"));
        let sides: [String; 2] = ["one\nyours\nthree\nfour\nfive\n", "one\ntheirs\nmore\nthree\nfour\nFIVE\n"].map(str::to_owned);
        (Merge::new(BASE.to_owned(), sides, false, &disk), disk)
    }

    fn resolve(merge: &mut Merge, index: usize, answer: Answer) {
        let text: String = merge.resolve(&[index], answer);
        merge.follow(&text);
    }

    #[test]
    fn a_conflict_shows_what_was_there_before() {
        let (merge, disk): (Merge, String) = simple();
        assert_eq!(merge.result(), "one\ntwo\nthree\nfour\nFIVE\n");
        assert_eq!((merge.count(), merge.open(), merge.answer(0)), (1, 1, Answer::Open));
        assert_eq!(merge.disk(), disk);
    }

    #[test]
    fn answers_take_the_place_of_the_markers() {
        let expected: [(Answer, &str); 5] = [
            (Answer::Yours, "yours\n"),
            (Answer::Theirs, "theirs\nmore\n"),
            (Answer::YoursThenTheirs, "yours\ntheirs\nmore\n"),
            (Answer::TheirsThenYours, "theirs\nmore\nyours\n"),
            (Answer::Kept, "two\n"),
        ];
        for (answer, lines) in expected {
            let (mut merge, disk): (Merge, String) = simple();
            resolve(&mut merge, 0, answer);
            assert_eq!((merge.answer(0), merge.open()), (answer, 0));
            assert_eq!(merge.result(), format!("one\n{lines}three\nfour\nFIVE\n"));
            assert_eq!(merge.disk(), merge.result());
            resolve(&mut merge, 0, Answer::Open);
            assert_eq!((merge.disk(), merge.open()), (disk, 1));
        }
    }

    #[test]
    fn sides_add_up_in_the_order_they_are_picked() {
        assert_eq!(Answer::Open.with(0).with(1), Answer::YoursThenTheirs);
        assert_eq!(Answer::Edited.with(1).with(0), Answer::TheirsThenYours);
    }

    #[test]
    fn a_rebase_swaps_the_sides() {
        let disk: String = format!("one\n{}three\nfour\nfive\n", marked("onto\n", "mine\n"));
        let sides: [String; 2] = ["one\nmine\nthree\nfour\nfive\n", "one\nonto\nthree\nfour\nfive\n"].map(str::to_owned);
        let mut merge: Merge = Merge::new(BASE.to_owned(), sides, true, &disk);
        assert_eq!(merge.disk(), disk);
        resolve(&mut merge, 0, Answer::Yours);
        assert_eq!(merge.result(), "one\nmine\nthree\nfour\nfive\n");
    }

    #[test]
    fn lines_written_by_hand_are_an_answer() {
        let (mut merge, _): (Merge, String) = simple();
        merge.follow("one\nmine\nthree\nfour\nFIVE\n");
        assert_eq!(merge.answer(0), Answer::Edited);
        assert_eq!(merge.disk(), "one\nmine\nthree\nfour\nFIVE\n");
        // back to what it was, by hand too
        merge.follow("one\ntwo\nthree\nfour\nFIVE\n");
        assert_eq!(merge.answer(0), Answer::Open);
    }

    #[test]
    fn edits_elsewhere_leave_a_conflict_alone() {
        let (mut merge, disk): (Merge, String) = simple();
        merge.follow("zero\none\ntwo\nthree\nfour\nFIVE\n");
        merge.follow("zero\none\ntwo\nthree\nfour\nFIVE!\n");
        assert_eq!(merge.open(), 1);
        assert_eq!(merge.disk(), format!("zero\n{}", disk.replace("FIVE", "FIVE!")));
        // around it
        merge.follow("zero\none\nnew\ntwo\nthree\nfour\nFIVE!\n");
        merge.follow("zero\none\nnew\ntwo\nnew\nthree\nfour\nFIVE!\n");
        assert_eq!(merge.open(), 1);
    }

    #[test]
    fn an_undo_brings_back_the_place_and_the_answer() {
        let (mut merge, disk): (Merge, String) = simple();
        let start: String = merge.result().to_owned();
        resolve(&mut merge, 0, Answer::YoursThenTheirs);
        let both: String = merge.result().to_owned();
        merge.follow(&start);
        assert_eq!((merge.answer(0), merge.disk()), (Answer::Open, disk));
        merge.follow(&both);
        assert_eq!(merge.answer(0), Answer::YoursThenTheirs);
        merge.follow("");
        assert_eq!(merge.answer(0), Answer::Edited);
        merge.follow(&both);
        assert_eq!(merge.answer(0), Answer::YoursThenTheirs);
    }

    #[test]
    fn a_file_with_some_answers_goes_on_from_the_disk() {
        let sides: [String; 2] =
            ["A\nsame\nsame\nsame\nB\n", "1\nsame\nsame\nsame\n2\n"].map(str::to_owned);
        let disk: String = format!("{}same\nsame\nsame\n{}", marked("A\n", "1\n"), marked("B\n", "2\n"));
        let mut merge: Merge = Merge::new("a\nsame\nsame\nsame\nb\n".to_owned(), sides.clone(), false, &disk);
        assert_eq!(merge.result(), "a\nsame\nsame\nsame\nb\n");
        resolve(&mut merge, 0, Answer::Theirs);
        let left: String = merge.disk();
        assert_eq!(left, format!("1\nsame\nsame\nsame\n{}", marked("B\n", "2\n")));
        let mut again: Merge = Merge::new("a\nsame\nsame\nsame\nb\n".to_owned(), sides, false, &left);
        assert_eq!((again.count(), again.result()), (1, "1\nsame\nsame\nsame\nb\n"));
        resolve(&mut again, 0, Answer::Yours);
        assert_eq!(again.disk(), "1\nsame\nsame\nsame\nB\n");
    }

    #[test]
    fn every_open_conflict_can_take_the_same_side() {
        let sides: [String; 2] = ["A\nsame\nB\n", "1\nsame\n2\n"].map(str::to_owned);
        let disk: String = format!("{}same\n{}", marked("A\n", "1\n"), marked("B\n", "2\n"));
        let mut merge: Merge = Merge::new("a\nsame\nb\n".to_owned(), sides, false, &disk);
        resolve(&mut merge, 1, Answer::Yours);
        let text: String = merge.resolve(&merge.open_ones(), Answer::Theirs);
        merge.follow(&text);
        assert_eq!((merge.disk().as_str(), merge.open()), ("1\nsame\nB\n", 0));
    }

    #[test]
    fn deleted_lines_are_a_side_too() {
        let disk: String = format!("one\n{}three\nfour\nfive\n", marked("", "TWO\n"));
        let sides: [String; 2] = ["one\nthree\nfour\nfive\n", "one\nTWO\nthree\nfour\nfive\n"].map(str::to_owned);
        let mut merge: Merge = Merge::new(BASE.to_owned(), sides, false, &disk);
        assert_eq!(merge.result(), BASE);
        resolve(&mut merge, 0, Answer::Yours);
        assert_eq!((merge.answer(0), merge.disk().as_str()), (Answer::Yours, "one\nthree\nfour\nfive\n"));
    }

    #[test]
    fn a_file_added_by_both_starts_from_nothing() {
        let mut merge: Merge =
            Merge::new(String::new(), ["a\n", "b\n"].map(str::to_owned), false, &marked("a\n", "b\n"));
        assert_eq!((merge.result(), merge.is_base_empty(0)), ("", true));
        resolve(&mut merge, 0, Answer::Kept);
        assert_eq!((merge.answer(0), merge.disk().as_str()), (Answer::Kept, ""));
        resolve(&mut merge, 0, Answer::Theirs);
        assert_eq!(merge.disk(), "b\n");
    }

    #[test]
    fn the_base_that_git_wrote_is_the_one_shown() {
        let disk: &str = "one\n<<<<<<< HEAD\nx\n||||||| abc\nTWO?\n=======\ny\n>>>>>>> other\nthree\nfour\nfive\n";
        let sides: [String; 2] = ["one\nx\nthree\nfour\nfive\n", "one\ny\nthree\nfour\nfive\n"].map(str::to_owned);
        let merge: Merge = Merge::new(BASE.to_owned(), sides, false, disk);
        assert_eq!(merge.result(), "one\nTWO?\nthree\nfour\nfive\n");
        assert_eq!(merge.disk(), disk);
    }

    #[test]
    fn what_only_looks_like_a_marker_is_text() {
        for text in ["<<<<<<< a\nb\n", "=======\n>>>>>>> a\n", "<<<<<<<<\n=======\n>>>>>>>>\n", "Title\n=======\n"] {
            assert_eq!(hunks_of(&split(text)), []);
        }
    }

    /// Every line is in one block, in order, and blocks without a change are the same everywhere.
    fn check_blocks(merge: &Merge) {
        let texts: [Vec<&str>; 3] = [split(merge.side(0)), split(merge.result()), split(merge.side(1))];
        let mut done: [usize; 3] = [0; 3];
        for block in merge.blocks() {
            for pane in 0..3 {
                assert_eq!(block.lines[pane].start, done[pane]);
                done[pane] = block.lines[pane].end;
            }
            let lines: [&[&str]; 3] = std::array::from_fn(|pane| &texts[pane][block.lines[pane].clone()]);
            if block.kind == BlockKind::Same {
                assert!(is_same(lines[0], lines[1]) && is_same(lines[1], lines[2]));
            }
        }
        assert_eq!(done, texts.each_ref().map(Vec::len));
    }

    #[test]
    fn blocks_keep_the_texts_level() {
        let (mut merge, _): (Merge, String) = simple();
        let kinds: Vec<BlockKind> = merge.blocks().iter().map(|block| block.kind).collect();
        let changed: BlockKind = BlockKind::Changed(Some(1));
        assert_eq!(kinds, [BlockKind::Same, BlockKind::Conflict(0), BlockKind::Same, changed, BlockKind::Same]);
        assert_eq!(merge.blocks()[1].lines, [1..2, 1..2, 1..3]);
        check_blocks(&merge);
        for answer in [Answer::YoursThenTheirs, Answer::Yours, Answer::Open, Answer::Kept] {
            resolve(&mut merge, 0, answer);
            check_blocks(&merge);
        }
        for text in ["", "one", "new\none\ntwo\nx\nthree\nFIVE", "five\nfour\nthree\ntwo\none"] {
            merge.follow(text);
            check_blocks(&merge);
        }
    }

    #[test]
    fn places_follow_the_edits() {
        assert_eq!(follow_edit(&(4..6), &(1..2), 3), (6..8, false));
        assert_eq!(follow_edit(&(4..6), &(4..4), 1), (5..7, false));
        assert_eq!(follow_edit(&(4..6), &(6..6), 1), (4..6, false));
        assert_eq!(follow_edit(&(4..6), &(5..6), 0), (4..5, true));
        assert_eq!(follow_edit(&(4..6), &(3..5), 1), (4..5, true));
        assert_eq!(follow_edit(&(4..6), &(5..9), 1), (4..6, true));
        assert_eq!(follow_edit(&(4..6), &(0..9), 1), (1..1, true));
        // nothing there yet: what is written goes in it
        assert_eq!(follow_edit(&(4..4), &(4..4), 2), (4..6, true));
        assert_eq!(follow_edit(&(4..4), &(4..5), 1), (4..4, false));
    }
}
