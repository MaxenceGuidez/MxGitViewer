use super::command;
use super::status::{ChangeKind, FileChange};
use anyhow::{Context as _, Result, bail};
use gix::ObjectId;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::hash::BuildHasher as _;
use std::ops::Range;
use std::path::Path;

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const MAX_FILE_SIZE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Context,
    Changed,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub number: u32,
    pub text: String,
    /// Bytes that differ from the facing line.
    pub emphasis: Option<Range<usize>>,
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

#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    pub rows: Vec<DiffRow>,
    /// Rows of every change block.
    pub blocks: Vec<Range<usize>>,
    /// Whether rows can be committed one by one.
    pub is_divisible: bool,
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
            let text = |index: usize| side(&self.rows[index]).map(|line| &line.text);
            let closest: Option<usize> = (0..self.rows.len())
                .filter(|other| changed(other) && !found.contains(other) && text(*other) == text(index))
                .min_by_key(|other| other.abs_diff(index));
            found.extend(closest);
        }
        found
    }
}

/// Reads a file of the working tree as is.
pub fn read_file(workdir: &Path, path: &str) -> Result<FileDiff> {
    let content: Vec<u8> = std::fs::read(workdir.join(path))?;
    let mut file: FileDiff = display(added_rows(&content));
    file.blocks.clear();
    for row in &mut file.rows {
        row.kind = RowKind::Context;
        row.key = None;
    }
    Ok(file)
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

fn added_rows(content: &[u8]) -> Result<Vec<RawRow<'_>>, &'static str> {
    if content.len() > MAX_FILE_SIZE { return Err("File is too large to display"); }
    if is_binary(content) { return Err("Binary file"); }
    if content.is_empty() { return Err("File is empty"); }
    Ok(content
        .split_inclusive(|&byte| byte == b'\n')
        .enumerate()
        .map(|(index, line)| {
            let content: &[u8] = line.strip_suffix(b"\n").unwrap_or(line);
            let right: RawLine<'_> =
                RawLine { number: index as u32 + 1, content, has_newline: content.len() < line.len() };
            RawRow { kind: RowKind::Added, left: None, right: Some(right) }
        })
        .collect())
}

fn split_rows(output: &[u8]) -> Result<Vec<RawRow<'_>>, &'static str> {
    if output.is_empty() { return Err("Contents are identical"); }
    if output.len() > 2 * MAX_FILE_SIZE { return Err("File is too large to display"); }
    let mut rows: Vec<RawRow<'_>> = Vec::new();
    let mut removed: Vec<RawLine<'_>> = Vec::new();
    let mut added: Vec<RawLine<'_>> = Vec::new();
    let mut numbers: Option<(u32, u32)> = None;
    let mut previous: u8 = 0;
    for raw in output.strip_suffix(b"\n").unwrap_or(output).split(|&byte| byte == b'\n') {
        let Some((old, new)) = numbers.as_mut() else {
            if raw.starts_with(b"Binary files ") { return Err("Binary file"); }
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

fn flush<'a>(rows: &mut Vec<RawRow<'a>>, removed: &mut Vec<RawLine<'a>>, added: &mut Vec<RawLine<'a>>) {
    let mut left = removed.drain(..);
    let mut right = added.drain(..);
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
    let mut diff: FileDiff = FileDiff::default();
    for (index, (row, key)) in rows.iter().zip(row_keys(&rows)).enumerate() {
        let mut left: Option<Line> = row.left.map(display_line);
        let mut right: Option<Line> = row.right.map(display_line);
        if row.kind == RowKind::Changed
            && let (Some(left), Some(right)) = (&mut left, &mut right)
        {
            emphasize(left, right);
        }
        if row.kind != RowKind::Context {
            match diff.blocks.last_mut() {
                Some(block) if block.end == index => block.end += 1,
                _ => diff.blocks.push(index..index + 1),
            }
        }
        diff.rows.push(DiffRow { kind: row.kind, left, right, key });
    }
    diff
}

fn display_line(line: RawLine<'_>) -> Line {
    // tabs have no width in the text renderer
    Line { number: line.number, text: String::from_utf8_lossy(line.text()).replace('\t', "    "), emphasis: None }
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

fn emphasize(left: &mut Line, right: &mut Line) {
    let prefix: usize = left
        .text
        .chars()
        .zip(right.text.chars())
        .take_while(|(left, right)| left == right)
        .map(|(character, _)| character.len_utf8())
        .sum();
    let suffix: usize = left.text[prefix..]
        .chars()
        .rev()
        .zip(right.text[prefix..].chars().rev())
        .take_while(|(left, right)| left == right)
        .map(|(character, _)| character.len_utf8())
        .sum();
    // a pair with nothing in common is a rewrite, marking it all adds noise
    if left.text[..prefix].trim().is_empty() && suffix == 0 { return; }
    let range = |line: &Line| -> Option<Range<usize>> {
        let range: Range<usize> = prefix..line.text.len() - suffix;
        (!range.is_empty()).then_some(range)
    };
    left.emphasis = range(left);
    right.emphasis = range(right);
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
        assert_eq!(diff.rows[1].left.as_ref().unwrap().emphasis, Some(8..9));
        assert_eq!(diff.rows[4].right.as_ref().unwrap().number, 4);
    }

    #[test]
    fn content_that_looks_like_a_header_is_kept() {
        let output: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n--- old\n+++ new\n\\ No newline at end of file\n";
        let diff: FileDiff = display(split_rows(output.as_bytes()));
        assert_eq!(diff.rows.len(), 1);
        assert_eq!(diff.rows[0].left.as_ref().unwrap().text, "-- old");
        assert_eq!(diff.rows[0].right.as_ref().unwrap().text, "++ new");
    }

    #[test]
    fn reports_binary_files() {
        let diff: FileDiff = display(split_rows(b"diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n"));
        assert_eq!(diff.notice, Some("Binary file"));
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
    fn identical_rows_are_told_apart() {
        let diff: FileDiff = display(added_rows(b"x\nx\r\n"));
        assert_ne!(diff.rows[0].key, diff.rows[1].key);
    }
}
