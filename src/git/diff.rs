use super::command;
use super::line_changes::{self, LineChange};
use super::status::{ChangeKind, FileChange};
use crate::filesystem::text;
use anyhow::{Context as _, Result, bail};
use gix::ObjectId;
use gix::diff::blob::Algorithm;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::hash::BuildHasher as _;
use std::ops::Range;
use std::path::Path;

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
pub const BINARY: &str = "Binary file";
pub const TOO_LARGE: &str = "File is too large to display";
const MAX_FILE_SIZE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Context,
    Changed,
    Added,
    Removed,
}

/// Line of one side. Its text is a part of the text of the diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub number: u32,
    start: u32,
    end: u32,
    /// Bytes that differ from the facing line.
    emphasis: Option<Range<u32>>,
}

impl Line {
    /// Bytes that differ from the facing line.
    pub fn emphasis(&self) -> Option<Range<usize>> {
        self.emphasis.as_ref().map(|range| range.start as usize..range.end as usize)
    }
}

/// Identifies a changed row by its content, so that it survives edits made elsewhere in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RowKey {
    hash: u64,
    /// Rank among the identical rows of the file.
    occurrence: u32,
}

/// Rows of a file to commit.
pub type RowSelection = FxHashSet<RowKey>;

/// One side-by-side row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    pub left: Option<Line>,
    pub right: Option<Line>,
    /// Set on changed rows.
    pub key: Option<RowKey>,
}

impl DiffRow {
    /// Line of a side, the one before first.
    pub fn side(&self, side: usize) -> Option<&Line> {
        if side == 0 { self.left.as_ref() } else { self.right.as_ref() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    /// Text of every line, one allocation for the whole file. Both sides of an unchanged row share theirs.
    text: String,
    pub rows: Vec<DiffRow>,
    /// Rows of every change block.
    pub blocks: Vec<Range<usize>>,
    /// Whether rows can be committed one by one.
    pub is_divisible: bool,
    /// Whether the last line of each side has an ending.
    ends_with_newline: [bool; 2],
    pub notice: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSource {
    Worktree,
    Commit { id: ObjectId, parent: Option<ObjectId> },
}

#[derive(Clone, Copy, Debug)]
struct RawLine<'a> {
    number: u32,
    content: &'a [u8],
    has_newline: bool,
}

impl<'a> RawLine<'a> {
    /// Same text whether line endings are converted or not.
    fn text(self) -> &'a [u8] {
        self.content.strip_suffix(b"\r").unwrap_or(self.content)
    }
}

#[derive(Clone, Debug)]
struct RawRow<'a> {
    kind: RowKind,
    left: Option<RawLine<'a>>,
    right: Option<RawLine<'a>>,
}

/// Diffs a file with its full content as context.
pub fn read(workdir: &Path, source: &DiffSource, change: &FileChange, has_head: bool) -> Result<FileDiff> {
    if change.kind == ChangeKind::Untracked {
        let mut file: FileDiff = display(added_rows(&std::fs::read(workdir.join(&change.path))?));
        file.is_divisible = !file.rows.is_empty();
        return Ok(file);
    }
    let output: Vec<u8> = raw_diff(workdir, source, change, has_head)?;
    let mut file: FileDiff = display(split_rows(&output));
    file.is_divisible = *source == DiffSource::Worktree
        && change.kind != ChangeKind::Conflicted
        && !file.rows.is_empty()
        && !has_several_files(&output);
    Ok(file)
}

/// Lines of a diff, numbered from 1 in the version they belong to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineNumbers {
    pub removed: Vec<u32>,
    pub added: Vec<u32>,
}

impl FileDiff {
    pub fn text(&self, line: &Line) -> &str {
        &self.text[line.start as usize..line.end as usize]
    }

    /// Whole text of a side, the one before first. None when it has no line.
    pub fn side(&self, side: usize) -> Option<String> {
        let mut text: String = String::new();
        for line in self.lines(side) {
            text.push_str(self.text(line));
            text.push('\n');
        }
        if text.is_empty() { return None; }
        if !self.ends_with_newline[side] {
            text.pop();
        }
        Some(text)
    }

    /// Changes that lead from the version before to the one after, in order.
    pub fn changes(&self) -> Vec<LineChange> {
        let mut changes: Vec<LineChange> = Vec::new();
        let (mut before, mut after): (usize, usize) = (0, 0);
        let mut is_open: bool = false;
        for row in &self.rows {
            let is_changed: bool = row.key.is_some();
            if is_changed && !is_open {
                changes.push(LineChange { before: before..before, after: after..after });
            }
            is_open = is_changed;
            before += usize::from(row.left.is_some());
            after += usize::from(row.right.is_some());
            if let Some(change) = changes.last_mut().filter(|_| is_changed) {
                change.before.end = before;
                change.after.end = after;
            }
        }
        changes
    }

    /// Lines of a side, in order.
    pub fn lines(&self, side: usize) -> impl Iterator<Item = &Line> {
        self.rows.iter().filter_map(move |row| row.side(side))
    }

    /// Shows as unchanged the rows where only spaces are. They keep their key, since they are committed all the same.
    pub fn ignore_spaces(&mut self) {
        for index in 0..self.rows.len() {
            let row: &DiffRow = &self.rows[index];
            let (RowKind::Changed, Some(left), Some(right)) = (row.kind, &row.left, &row.right) else { continue };
            if !words(self.text(left)).eq(words(self.text(right))) { continue; }
            let row: &mut DiffRow = &mut self.rows[index];
            row.kind = RowKind::Context;
            for line in [&mut row.left, &mut row.right].into_iter().flatten() {
                line.emphasis = None;
            }
        }
        self.blocks = blocks_of(&self.rows);
    }

    /// Whether some rows look unchanged while they are not.
    pub fn hides_spaces(&self) -> bool {
        self.rows.iter().any(|row| row.kind == RowKind::Context && row.key.is_some())
    }

    /// Whether the side after is this text.
    pub fn leads_to(&self, text: &str) -> bool {
        self.lines(1).map(|line| self.text(line)).eq(text.lines())
    }

    /// Lines of the changed rows that are not selected.
    pub fn lines_without(&self, selection: &RowSelection) -> LineNumbers {
        let left_out = || self.rows.iter().filter(|row| row.key.is_some_and(|key| !selection.contains(&key)));
        LineNumbers {
            removed: left_out().filter_map(|row| row.left.as_ref()).map(|line| line.number).collect(),
            added: left_out().filter_map(|row| row.right.as_ref()).map(|line| line.number).collect(),
        }
    }

    /// Changed rows that have none of these lines.
    pub fn rows_without(&self, lines: &LineNumbers) -> RowSelection {
        let removed: FxHashSet<usize> = self.rows_of(&lines.removed, |row| row.left.as_ref());
        let added: FxHashSet<usize> = self.rows_of(&lines.added, |row| row.right.as_ref());
        self.rows
            .iter()
            .enumerate()
            .filter(|(index, _)| !removed.contains(index) && !added.contains(index))
            .filter_map(|(_, row)| row.key)
            .collect()
    }

    /// Rows showing lines on one side. Tools do not always blame the same one of several identical lines, so a line
    /// that did not change here stands for the closest identical one that did.
    fn rows_of(&self, numbers: &[u32], side: impl Fn(&DiffRow) -> Option<&Line>) -> FxHashSet<usize> {
        if numbers.is_empty() { return FxHashSet::default(); }
        let mut rows: Vec<Option<usize>> = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            if let Some(line) = side(row) {
                rows.resize(line.number as usize + 1, None);
                rows[line.number as usize] = Some(index);
            }
        }
        let changed = |index: &usize| self.rows[*index].key.is_some();
        let mut found: FxHashSet<usize> = FxHashSet::default();
        for &number in numbers {
            let Some(index) = rows.get(number as usize).copied().flatten() else { continue };
            if changed(&index) {
                found.insert(index);
                continue;
            }
            let text = |index: usize| side(&self.rows[index]).map(|line| self.text(line));
            let closest: Option<usize> = (0..self.rows.len())
                .filter(|other| changed(other) && !found.contains(other) && text(*other) == text(index))
                .min_by_key(|other| other.abs_diff(index));
            found.extend(closest);
        }
        found
    }
}

/// Why a content has no text to display.
pub fn notice_of(content: &[u8]) -> Option<&'static str> {
    if content.len() > MAX_FILE_SIZE { return Some(TOO_LARGE); }
    is_binary(content).then_some(BINARY)
}

/// Compares two texts, with the algorithm that git takes by default.
pub fn between<'a>(before: &'a str, after: &'a str) -> FileDiff {
    let changes: Vec<LineChange> = line_changes::compare(before.lines(), after.lines(), Algorithm::Myers);
    let (left, right): (Vec<RawLine<'a>>, Vec<RawLine<'a>>) =
        (raw_lines(before.as_bytes()).collect(), raw_lines(after.as_bytes()).collect());
    let mut rows: Vec<RawRow<'a>> = Vec::with_capacity(left.len().max(right.len()));
    let mut done: (usize, usize) = (0, 0);
    let mut keep = |rows: &mut Vec<RawRow<'a>>, end: usize, next: (usize, usize)| {
        let same = left[done.0..end].iter().zip(&right[done.1..]);
        rows.extend(same.map(|(left, right)| RawRow { kind: RowKind::Context, left: Some(*left), right: Some(*right) }));
        done = next;
    };
    for LineChange { before, after } in changes {
        keep(&mut rows, before.start, (before.end, after.end));
        flush(&mut rows, &mut left[before].to_vec(), &mut right[after].to_vec());
    }
    keep(&mut rows, left.len(), (left.len(), right.len()));
    display(Ok(rows))
}

/// Content of a file once only the selected rows are applied to its committed version.
pub fn select_rows(workdir: &Path, change: &FileChange, selection: &RowSelection, has_head: bool) -> Result<Vec<u8>> {
    if change.kind == ChangeKind::Untracked {
        // let git apply its filters, line endings above all
        let id: String = command::run(workdir, &["hash-object", "-w", "--", &change.path])?;
        let content: Vec<u8> = command::read(workdir, &["cat-file", "blob", &id])?;
        return assemble(added_rows(&content), selection);
    }
    let output: Vec<u8> = raw_diff(workdir, &DiffSource::Worktree, change, has_head)?;
    if has_several_files(&output) { bail!("{} changed too much to commit only some of its lines", change.path); }
    assemble(split_rows(&output), selection).with_context(|| format!("Cannot commit a part of {}", change.path))
}

/// A rename that git reports as a removed file and an added one.
fn has_several_files(output: &[u8]) -> bool {
    // lines of the files themselves start with a space, a plus or a minus
    memchr::memmem::find_iter(output, b"\ndiff --git ").next().is_some()
}

fn assemble(rows: Result<Vec<RawRow<'_>>, &'static str>, selection: &RowSelection) -> Result<Vec<u8>> {
    let rows: Vec<RawRow<'_>> = rows.map_err(anyhow::Error::msg)?;
    let keys: Vec<Option<RowKey>> = row_keys(&rows);
    if keys.iter().flatten().filter(|key| selection.contains(key)).count() != selection.len() {
        bail!("The selected lines were edited since. Open the file to review them.");
    }
    let mut content: Vec<u8> = Vec::new();
    let mut ends_with_newline: bool = true;
    for (row, key) in rows.iter().zip(keys) {
        let is_selected: bool = key.is_some_and(|key| selection.contains(&key));
        let Some(line) = (if is_selected { row.right } else { row.left }) else { continue };
        if !ends_with_newline {
            content.push(b'\n');
        }
        content.extend_from_slice(line.content);
        ends_with_newline = line.has_newline;
        if ends_with_newline {
            content.push(b'\n');
        }
    }
    Ok(content)
}

fn raw_diff(workdir: &Path, source: &DiffSource, change: &FileChange, has_head: bool) -> Result<Vec<u8>> {
    let mut args: Vec<String> = [
        "--literal-pathspecs",
        "-c",
        "diff.suppressBlankEmpty=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        "-U1000000",
    ]
    .map(str::to_owned)
    .into();
    match source {
        DiffSource::Worktree => args.push(if has_head { "HEAD".to_owned() } else { EMPTY_TREE.to_owned() }),
        DiffSource::Commit { id, parent } => {
            args.push(parent.map_or_else(|| EMPTY_TREE.to_owned(), |parent| parent.to_string()));
            args.push(id.to_string());
        }
    }
    args.push("--".to_owned());
    args.extend(change.all_paths().cloned());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    command::read(workdir, &args)
}

fn is_binary(content: &[u8]) -> bool {
    memchr::memchr(0, &content[..content.len().min(8000)]).is_some()
}

fn raw_lines(content: &[u8]) -> impl Iterator<Item = RawLine<'_>> {
    content.split_inclusive(|&byte| byte == b'\n').enumerate().map(|(index, line)| {
        let content: &[u8] = line.strip_suffix(b"\n").unwrap_or(line);
        RawLine { number: index as u32 + 1, content, has_newline: content.len() < line.len() }
    })
}

fn added_rows(content: &[u8]) -> Result<Vec<RawRow<'_>>, &'static str> {
    if let Some(notice) = notice_of(content) { return Err(notice); }
    if content.is_empty() { return Err("File is empty"); }
    Ok(raw_lines(content).map(|line| RawRow { kind: RowKind::Added, left: None, right: Some(line) }).collect())
}

fn split_rows(output: &[u8]) -> Result<Vec<RawRow<'_>>, &'static str> {
    if output.is_empty() { return Err("Contents are identical"); }
    if output.len() > 2 * MAX_FILE_SIZE { return Err(TOO_LARGE); }
    let mut rows: Vec<RawRow<'_>> = Vec::new();
    let mut removed: Vec<RawLine<'_>> = Vec::new();
    let mut added: Vec<RawLine<'_>> = Vec::new();
    let mut numbers: Option<(u32, u32)> = None;
    let mut previous: u8 = 0;
    for raw in output.strip_suffix(b"\n").unwrap_or(output).split(|&byte| byte == b'\n') {
        let Some((old, new)) = numbers.as_mut() else {
            if raw.starts_with(b"Binary files ") { return Err(BINARY); }
            numbers = hunk_start(raw);
            continue;
        };
        let Some((&marker, content)) = raw.split_first() else { continue };
        let line = |number: u32| RawLine { number, content, has_newline: true };
        match marker {
            b'-' => {
                removed.push(line(*old));
                *old += 1;
            }
            b'+' => {
                added.push(line(*new));
                *new += 1;
            }
            b' ' => {
                flush(&mut rows, &mut removed, &mut added);
                rows.push(RawRow { kind: RowKind::Context, left: Some(line(*old)), right: Some(line(*new)) });
                *old += 1;
                *new += 1;
            }
            // "\ No newline at end of file" is about the line before
            b'\\' => match previous {
                b'-' => removed.iter_mut().last().into_iter().for_each(|line| line.has_newline = false),
                b'+' => added.iter_mut().last().into_iter().for_each(|line| line.has_newline = false),
                _ => {
                    let sides = rows.last_mut().into_iter().flat_map(|row| row.left.iter_mut().chain(&mut row.right));
                    sides.for_each(|line| line.has_newline = false);
                }
            },
            b'@' => {
                flush(&mut rows, &mut removed, &mut added);
                numbers = hunk_start(raw);
            }
            b'd' => {
                // next file of a pair git did not detect as a rename
                flush(&mut rows, &mut removed, &mut added);
                numbers = None;
            }
            _ => {}
        }
        previous = marker;
    }
    flush(&mut rows, &mut removed, &mut added);
    if rows.is_empty() {
        return Err("File was renamed or its mode changed, its contents are identical");
    }
    Ok(rows)
}

/// Everything of a line but its spaces.
fn words(line: &str) -> impl Iterator<Item = char> {
    line.chars().filter(|character| !character.is_whitespace())
}

/// Rows of a change. Lines that only moved to the right face each other, and the others go in order in between.
fn flush<'a>(rows: &mut Vec<RawRow<'a>>, removed: &mut Vec<RawLine<'a>>, added: &mut Vec<RawLine<'a>>) {
    let mut done: (usize, usize) = (0, 0);
    if !removed.is_empty() && !added.is_empty() {
        let [left, right]: [Vec<String>; 2] = [&*removed, &*added]
            .map(|lines| lines.iter().map(|line| words(&String::from_utf8_lossy(line.content)).collect()).collect());
        let ends: LineChange = LineChange { before: left.len()..left.len(), after: right.len()..right.len() };
        let changes: Vec<LineChange> =
            line_changes::compare(left.iter().map(String::as_str), right.iter().map(String::as_str), Algorithm::Myers);
        for LineChange { before, after } in changes.into_iter().chain([ends]) {
            for (left, right) in removed[done.0..before.start].iter().zip(&added[done.1..after.start]) {
                rows.push(RawRow { kind: RowKind::Changed, left: Some(*left), right: Some(*right) });
            }
            pair(rows, &removed[before.clone()], &added[after.clone()]);
            done = (before.end, after.end);
        }
    } else {
        pair(rows, removed, added);
    }
    removed.clear();
    added.clear();
}

fn pair<'a>(rows: &mut Vec<RawRow<'a>>, removed: &[RawLine<'a>], added: &[RawLine<'a>]) {
    let (mut left, mut right) = (removed.iter().copied(), added.iter().copied());
    loop {
        let (left, right): (Option<RawLine<'a>>, Option<RawLine<'a>>) = (left.next(), right.next());
        let kind: RowKind = match (left, right) {
            (Some(_), Some(_)) => RowKind::Changed,
            (Some(_), None) => RowKind::Removed,
            (None, Some(_)) => RowKind::Added,
            (None, None) => break,
        };
        rows.push(RawRow { kind, left, right });
    }
}

fn row_keys(rows: &[RawRow<'_>]) -> Vec<Option<RowKey>> {
    let mut occurrences: FxHashMap<u64, u32> = FxHashMap::default();
    rows.iter()
        .map(|row| {
            if row.kind == RowKind::Context { return None; }
            let hash: u64 = FxBuildHasher.hash_one((row.left.map(RawLine::text), row.right.map(RawLine::text)));
            let count: &mut u32 = occurrences.entry(hash).or_default();
            *count += 1;
            Some(RowKey { hash, occurrence: *count })
        })
        .collect()
}

fn display(rows: Result<Vec<RawRow<'_>>, &'static str>) -> FileDiff {
    let rows: Vec<RawRow<'_>> = match rows {
        Ok(rows) => rows,
        Err(notice) => return FileDiff { notice: Some(notice), ..FileDiff::default() },
    };
    let ends = |line: Option<RawLine<'_>>| line.is_none_or(|line| line.has_newline);
    let ends_with_newline: [bool; 2] =
        [ends(rows.iter().rev().find_map(|row| row.left)), ends(rows.iter().rev().find_map(|row| row.right))];
    let mut diff: FileDiff = FileDiff { rows: Vec::with_capacity(rows.len()), ends_with_newline, ..FileDiff::default() };
    for (row, key) in rows.iter().zip(row_keys(&rows)) {
        let mut left: Option<Line> = row.left.map(|line| display_line(line, &mut diff.text));
        let mut right: Option<Line> = match (&left, row.right) {
            (Some(left), Some(right)) if row.kind == RowKind::Context => Some(Line { number: right.number, ..left.clone() }),
            (_, right) => right.map(|line| display_line(line, &mut diff.text)),
        };
        if row.kind == RowKind::Changed
            && let (Some(left), Some(right)) = (&mut left, &mut right)
        {
            emphasize(left, right, &diff.text);
        }
        diff.rows.push(DiffRow { kind: row.kind, left, right, key });
    }
    diff.text.shrink_to_fit();
    diff.blocks = blocks_of(&diff.rows);
    diff
}

fn blocks_of(rows: &[DiffRow]) -> Vec<Range<usize>> {
    let mut blocks: Vec<Range<usize>> = Vec::new();
    for (index, _) in rows.iter().enumerate().filter(|(_, row)| row.kind != RowKind::Context) {
        match blocks.last_mut() {
            Some(block) if block.end == index => block.end += 1,
            _ => blocks.push(index..index + 1),
        }
    }
    blocks.shrink_to_fit();
    blocks
}

fn display_line(line: RawLine<'_>, shown: &mut String) -> Line {
    let start: u32 = shown.len() as u32;
    shown.push_str(&text::shown_line(line.content, line.number == 1));
    Line { number: line.number, start, end: shown.len() as u32, emphasis: None }
}

fn hunk_start(line: &[u8]) -> Option<(u32, u32)> {
    // the text after the ranges may hold any encoding
    let line: std::borrow::Cow<'_, str> = String::from_utf8_lossy(line);
    let mut fields = line.strip_prefix("@@ -")?.split(' ');
    let start = |field: &str| -> Option<u32> { field.split(',').next()?.parse().ok() };
    let old: u32 = start(fields.next()?)?;
    let new: u32 = start(fields.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

fn emphasize(left: &mut Line, right: &mut Line, text: &str) {
    let of = |line: &Line| -> &str { &text[line.start as usize..line.end as usize] };
    let (old, new): (&str, &str) = (of(left), of(right));
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(old, new)| old == new)
        .map(|(character, _)| character.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(old, new)| old == new)
        .map(|(character, _)| character.len_utf8())
        .sum();
    // a pair with nothing in common is a rewrite, marking it all adds noise
    if old[..prefix].trim().is_empty() && suffix == 0 { return; }
    let range = |text: &str| -> Option<Range<u32>> {
        let range: Range<u32> = prefix as u32..(text.len() - suffix) as u32;
        (!range.is_empty()).then_some(range)
    };
    left.emphasis = range(old);
    right.emphasis = range(new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_changed_lines_side_by_side() {
        let output: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,4 +1,4 @@\n a\n-let x = 1;\n-gone\n+let x = 2;\n b\n+c\n";
        let diff: FileDiff = display(split_rows(output.as_bytes()));
        let kinds: Vec<RowKind> = diff.rows.iter().map(|row| row.kind).collect();
        assert_eq!(
            kinds,
            [RowKind::Context, RowKind::Changed, RowKind::Removed, RowKind::Context, RowKind::Added]
        );
        assert_eq!(diff.blocks, [1..3, 4..5]);
        assert_eq!(diff.rows[1].left.as_ref().unwrap().emphasis(), Some(8..9));
        assert_eq!(diff.rows[4].right.as_ref().unwrap().number, 4);
    }

    #[test]
    fn changes_follow_the_lines_of_both_sides() {
        let change = |before: Range<usize>, after: Range<usize>| LineChange { before, after };
        let changes: Vec<LineChange> = between("a\nb\nc\nd\ne\n", "new\na\nC\nC2\nd\n").changes();
        assert_eq!(changes, [change(0..0, 0..1), change(1..3, 2..4), change(4..5, 5..5)]);
        let origins: Vec<Option<usize>> = (0..5).map(|line| line_changes::line_before(&changes, line)).collect();
        assert_eq!(origins, [None, Some(0), None, None, Some(3)]);
        assert!(between("a\n", "a\n").changes().is_empty());
    }

    #[test]
    fn spaces_can_be_left_out() {
        let (before, after): (&str, &str) = ("if a {\nrun( x );\n}\nend\n", "start\nif a {\n    run(x);\n}\t\nEnd\n");
        let whole: FileDiff = between(before, after);
        let mut diff: FileDiff = whole.clone();
        diff.ignore_spaces();
        let kinds: Vec<RowKind> = diff.rows.iter().map(|row| row.kind).collect();
        assert_eq!(kinds, [RowKind::Added, RowKind::Context, RowKind::Context, RowKind::Context, RowKind::Changed]);
        assert_eq!(diff.blocks, [0..1, 4..5]);
        // each side keeps its own spaces, and every row can still be picked
        assert_eq!([diff.side(0).unwrap().as_str(), diff.side(1).unwrap().as_str()], [before, after]);
        assert!(diff.rows.iter().map(|row| row.key).eq(whole.rows.iter().map(|row| row.key)));
        assert_eq!(diff.changes(), whole.changes());
        assert!(diff.hides_spaces() && !whole.hides_spaces());
    }

    #[test]
    fn a_block_that_moves_to_the_right_faces_itself() {
        let output: &str = "diff --git a/f b/f\n@@ -1,3 +1,5 @@\n-one\n-two\n-three\n+if a {\n+  one\n+  2\n+  three\n+}\n";
        let diff: FileDiff = display(split_rows(output.as_bytes()));
        let texts = |side: usize| -> Vec<Option<&str>> {
            diff.rows.iter().map(|row| row.side(side).map(|line| diff.text(line))).collect()
        };
        assert_eq!(texts(0), [None, Some("one"), Some("two"), Some("three"), None]);
        assert_eq!(texts(1), [Some("if a {"), Some("  one"), Some("  2"), Some("  three"), Some("}")]);
        // the condition alone goes in the commit, and nothing is lost
        let selection: RowSelection = [0, 4].iter().filter_map(|&row: &usize| diff.rows[row].key).collect();
        let content: Vec<u8> = assemble(split_rows(output.as_bytes()), &selection).unwrap();
        assert_eq!(String::from_utf8(content).unwrap(), "if a {\none\ntwo\nthree\n}\n");
    }

    #[test]
    fn content_that_looks_like_a_header_is_kept() {
        let output: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n--- old\n+++ new\n\\ No newline at end of file\n";
        let diff: FileDiff = display(split_rows(output.as_bytes()));
        assert_eq!(diff.rows.len(), 1);
        assert_eq!(diff.text(diff.rows[0].left.as_ref().unwrap()), "-- old");
        assert_eq!(diff.text(diff.rows[0].right.as_ref().unwrap()), "++ new");
    }

    #[test]
    fn reports_binary_files() {
        let diff: FileDiff = display(split_rows(b"diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n"));
        assert_eq!(diff.notice, Some(BINARY));
    }

    #[test]
    fn selected_rows_keep_their_place() {
        let output: &str = "diff --git a/f b/f\n@@ -1,4 +1,5 @@\n-a\n-b\n-c\n+A\n+B\n+C\n end\n+new\n\\ No newline at end of file\n";
        let keys: Vec<Option<RowKey>> =
            display(split_rows(output.as_bytes())).rows.iter().map(|row| row.key).collect();
        let pick = |rows: &[usize]| -> String {
            let selection: RowSelection = rows.iter().filter_map(|&row| keys[row]).collect();
            String::from_utf8(assemble(split_rows(output.as_bytes()), &selection).unwrap()).unwrap()
        };
        assert_eq!(pick(&[]), "a\nb\nc\nend\n");
        assert_eq!(pick(&[1]), "a\nB\nc\nend\n");
        assert_eq!(pick(&[0, 1, 2, 4]), "A\nB\nC\nend\nnew");
    }

    #[test]
    fn rows_and_line_numbers_match() {
        let output: &str = "diff --git a/f b/f\n@@ -1,3 +1,5 @@\n-a\n+A\n }\n+b\n+}\n end\n";
        let diff: FileDiff = display(split_rows(output.as_bytes()));
        let numbers = |removed: &[u32], added: &[u32]| LineNumbers { removed: removed.into(), added: added.into() };
        let kept: RowSelection = diff.rows_without(&numbers(&[], &[1, 3]));
        assert_eq!(kept.len(), 1);
        assert_eq!(diff.lines_without(&kept), numbers(&[1], &[1, 3]));
        // the other brace is the new one for a tool that aligns the file differently
        assert_eq!(diff.lines_without(&diff.rows_without(&numbers(&[], &[2]))), numbers(&[], &[4]));
    }

    #[test]
    fn unchanged_rows_share_their_text() {
        let diff: FileDiff = display(split_rows(b"diff --git a/f b/f\n@@ -1,2 +1,3 @@\n+new\n \tsame\r\n end\n"));
        let (left, right): (&Line, &Line) = (diff.rows[1].left.as_ref().unwrap(), diff.rows[1].right.as_ref().unwrap());
        assert_eq!((left.number, right.number), (1, 2));
        assert_eq!((diff.text(left), diff.text(right)), ("\tsame", "\tsame"));
        assert_eq!(diff.text, "new\tsameend");
    }

    #[test]
    fn identical_rows_are_told_apart() {
        let diff: FileDiff = display(added_rows(b"x\nx\r\n"));
        assert_ne!(diff.rows[0].key, diff.rows[1].key);
    }

    #[test]
    fn sides_give_their_text_back() {
        let output: &str = "diff --git a/f b/f\n@@ -1,3 +1,3 @@\n-a\n-b\n+A\n end\n+new\n\\ No newline at end of file\n";
        let diff: FileDiff = display(split_rows(output.as_bytes()));
        assert_eq!((diff.side(0).as_deref(), diff.side(1).as_deref()), (Some("a\nb\nend\n"), Some("A\nend\nnew")));
        assert!(diff.leads_to("A\r\nend\r\nnew"));
        assert!(!diff.leads_to("A\nend\n"));
        assert_eq!(display(added_rows(b"x\n")).side(0), None);
    }

    #[test]
    fn texts_compare_as_git_does() {
        let output: &str = "diff --git a/f b/f\n@@ -1,4 +1,5 @@\n a\n-let x = 1;\n-gone\n+let x = 2;\n b\n+c\n+d\n";
        let read: FileDiff = display(split_rows(output.as_bytes()));
        let compared: FileDiff = between(&read.side(0).unwrap(), &read.side(1).unwrap());
        assert_eq!((&compared.rows, &compared.blocks), (&read.rows, &read.blocks));
        assert!(between("", "").rows.is_empty());
        assert!(between("same\n", "same\n").blocks.is_empty());
        assert_eq!(between("", "new\n").rows[0].kind, RowKind::Added);
    }
}
