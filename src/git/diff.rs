use super::command;
use super::status::{ChangeKind, FileChange};
use anyhow::Result;
use gix::ObjectId;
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

/// One side-by-side row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    pub left: Option<Line>,
    pub right: Option<Line>,
}

#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    pub rows: Vec<DiffRow>,
    /// First row of every change block.
    pub blocks: Vec<usize>,
    pub notice: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSource {
    Worktree,
    Commit { id: ObjectId, parent: Option<ObjectId> },
}

/// Diffs a file with its full content as context.
pub fn read(workdir: &Path, source: &DiffSource, change: &FileChange, has_head: bool) -> Result<FileDiff> {
    if change.kind == ChangeKind::Untracked {
        return Ok(added_file(&std::fs::read(workdir.join(&change.path))?));
    }
    let mut args: Vec<String> = ["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff", "--find-renames", "-U1000000"]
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
    Ok(parse(&command::read(workdir, &args)?))
}

fn is_binary(content: &[u8]) -> bool {
    memchr::memchr(0, &content[..content.len().min(8000)]).is_some()
}

fn notice(notice: &'static str) -> FileDiff {
    FileDiff { notice: Some(notice), ..FileDiff::default() }
}

fn added_file(content: &[u8]) -> FileDiff {
    if content.len() > MAX_FILE_SIZE { return notice("File is too large to display"); }
    if is_binary(content) { return notice("Binary file"); }
    if content.is_empty() { return notice("File is empty"); }
    let rows: Vec<DiffRow> = String::from_utf8_lossy(content)
        .lines()
        .enumerate()
        .map(|(index, text)| DiffRow {
            kind: RowKind::Added,
            left: None,
            right: Some(line(index as u32 + 1, text)),
        })
        .collect();
    FileDiff { rows, blocks: vec![0], notice: None }
}

fn line(number: u32, text: &str) -> Line {
    // tabs have no width in the text renderer
    Line { number, text: text.trim_end_matches('\r').replace('\t', "    "), emphasis: None }
}

fn parse(output: &[u8]) -> FileDiff {
    if output.is_empty() { return notice("Contents are identical"); }
    if output.len() > 2 * MAX_FILE_SIZE { return notice("File is too large to display"); }
    let text: std::borrow::Cow<'_, str> = String::from_utf8_lossy(output);
    let mut diff: FileDiff = FileDiff::default();
    let mut removed: Vec<Line> = Vec::new();
    let mut added: Vec<Line> = Vec::new();
    let mut numbers: Option<(u32, u32)> = None;
    for raw in text.split_terminator('\n') {
        let Some((old, new)) = numbers.as_mut() else {
            if raw.starts_with("Binary files ") { return notice("Binary file"); }
            numbers = hunk_start(raw);
            continue;
        };
        let (marker, content) = raw.split_at_checked(1).unwrap_or(("", ""));
        match marker {
            "-" => {
                removed.push(line(*old, content));
                *old += 1;
            }
            "+" => {
                added.push(line(*new, content));
                *new += 1;
            }
            " " => {
                flush(&mut diff, &mut removed, &mut added);
                diff.rows.push(DiffRow {
                    kind: RowKind::Context,
                    left: Some(line(*old, content)),
                    right: Some(line(*new, content)),
                });
                *old += 1;
                *new += 1;
            }
            "@" => {
                flush(&mut diff, &mut removed, &mut added);
                numbers = hunk_start(raw);
            }
            "d" => {
                // next file of a pair git did not detect as a rename
                flush(&mut diff, &mut removed, &mut added);
                numbers = None;
            }
            _ => {}
        }
    }
    flush(&mut diff, &mut removed, &mut added);
    if diff.rows.is_empty() {
        return notice("File was renamed or its mode changed, its contents are identical");
    }
    diff
}

fn hunk_start(line: &str) -> Option<(u32, u32)> {
    let mut fields = line.strip_prefix("@@ -")?.split(' ');
    let start = |field: &str| -> Option<u32> { field.split(',').next()?.parse().ok() };
    let old: u32 = start(fields.next()?)?;
    let new: u32 = start(fields.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

fn flush(diff: &mut FileDiff, removed: &mut Vec<Line>, added: &mut Vec<Line>) {
    if removed.is_empty() && added.is_empty() { return; }
    diff.blocks.push(diff.rows.len());
    let mut left = removed.drain(..);
    let mut right = added.drain(..);
    loop {
        let row: DiffRow = match (left.next(), right.next()) {
            (Some(mut left), Some(mut right)) => {
                emphasize(&mut left, &mut right);
                DiffRow { kind: RowKind::Changed, left: Some(left), right: Some(right) }
            }
            (Some(left), None) => DiffRow { kind: RowKind::Removed, left: Some(left), right: None },
            (None, Some(right)) => DiffRow { kind: RowKind::Added, left: None, right: Some(right) },
            (None, None) => break,
        };
        diff.rows.push(row);
    }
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
        let diff: FileDiff = parse(output.as_bytes());
        let kinds: Vec<RowKind> = diff.rows.iter().map(|row| row.kind).collect();
        assert_eq!(
            kinds,
            [RowKind::Context, RowKind::Changed, RowKind::Removed, RowKind::Context, RowKind::Added]
        );
        assert_eq!(diff.blocks, [1, 4]);
        assert_eq!(diff.rows[1].left.as_ref().unwrap().emphasis, Some(8..9));
        assert_eq!(diff.rows[4].right.as_ref().unwrap().number, 4);
    }

    #[test]
    fn content_that_looks_like_a_header_is_kept() {
        let output: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n--- old\n+++ new\n\\ No newline at end of file\n";
        let diff: FileDiff = parse(output.as_bytes());
        assert_eq!(diff.rows.len(), 1);
        assert_eq!(diff.rows[0].left.as_ref().unwrap().text, "-- old");
        assert_eq!(diff.rows[0].right.as_ref().unwrap().text, "++ new");
    }

    #[test]
    fn reports_binary_files() {
        let diff: FileDiff = parse(b"diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n");
        assert_eq!(diff.notice, Some("Binary file"));
    }
}
