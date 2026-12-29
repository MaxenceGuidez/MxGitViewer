//! Lines of a text that differ from the committed version, recomputed while it is edited.

use super::contents::{self, Version};
use super::diff::DiffSource;
use super::status::FileChange;
use crate::filesystem::text;
use anyhow::Result;
use gix::diff::blob::{Algorithm, Diff, InternedInput};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineChangeKind {
    Added,
    Modified,
    /// Lines that are gone, between two others.
    Deleted,
}

/// Lines that took the place of others. Both are counted from zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineChange {
    pub before: Range<usize>,
    pub after: Range<usize>,
}

impl LineChange {
    pub fn kind(&self) -> LineChangeKind {
        match (self.before.is_empty(), self.after.is_empty()) {
            (true, _) => LineChangeKind::Added,
            (_, true) => LineChangeKind::Deleted,
            _ => LineChangeKind::Modified,
        }
    }

    /// Whether a line shows this change. Deleted lines show on both of their neighbours.
    pub fn touches(&self, line: usize) -> bool {
        match self.kind() {
            LineChangeKind::Deleted => line == self.after.start || line + 1 == self.after.start,
            _ => self.after.contains(&line),
        }
    }
}

/// Line that one of the new text comes from, unless it changed. `changes` are in order.
pub fn line_before(changes: &[LineChange], line: usize) -> Option<usize> {
    let above: usize = changes.partition_point(|change| change.after.end <= line);
    if changes.get(above).is_some_and(|change| change.after.contains(&line)) { return None; }
    match above.checked_sub(1).map(|last| &changes[last]) {
        Some(last) => Some(line - last.after.end + last.before.end),
        None => Some(line),
    }
}

/// Committed version of a file that is being edited.
#[derive(Clone, Debug)]
pub struct Committed {
    pub version: Version,
    text: String,
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    // an editor shows an empty line after the last ending, so that one counts too
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line))
}

/// Changes that lead from a text to another, in order.
pub fn between(before: &str, after: &str) -> Vec<LineChange> {
    compare(lines(before), lines(after), Algorithm::Histogram)
}

/// Changes that lead from some lines to others, in order.
pub(super) fn compare<'a>(
    before: impl Iterator<Item = &'a str>,
    after: impl Iterator<Item = &'a str>,
    algorithm: Algorithm,
) -> Vec<LineChange> {
    let mut input: InternedInput<&str> = InternedInput::default();
    input.update_before(before);
    input.update_after(after);
    let mut diff: Diff = Diff::compute(algorithm, &input);
    diff.postprocess_lines(&input);
    diff.hunks()
        .map(|hunk| LineChange {
            before: hunk.before.start as usize..hunk.before.end as usize,
            after: hunk.after.start as usize..hunk.after.end as usize,
        })
        .collect()
}

impl Committed {
    /// None when there is nothing to compare the file with: it is new, or it is not a text.
    ///
    /// `known` is given back when it is still the right one.
    pub fn read(
        workdir: &Path,
        path: &str,
        change: Option<&FileChange>,
        known: Option<Arc<Self>>,
    ) -> Result<Option<Arc<Self>>> {
        let version: Option<Version> = match change {
            Some(change) => contents::versions(workdir, &DiffSource::Worktree, change)?[0].take(),
            None => match contents::commits(workdir, &DiffSource::Worktree)?[0] {
                Some(head) => contents::version_at(workdir, Some(head), path)?,
                None => None,
            },
        };
        let Some(version) = version else { return Ok(None) };
        if known.as_ref().is_some_and(|known| known.version == version) { return Ok(known); }
        let content: Vec<u8> = version.read(workdir)?;
        Ok(text::parse(&content).ok().map(|file| Arc::new(Self { version, text: file.text })))
    }

    /// Changes that lead to `text`, in order.
    pub fn changes(&self, text: &str) -> Vec<LineChange> {
        between(&self.text, text)
    }

    /// Lines that a change replaced.
    pub fn lines_of(&self, change: &LineChange) -> Vec<&str> {
        lines(&self.text).skip(change.before.start).take(change.before.len()).collect()
    }

    /// Edit that takes a change back: the bytes of `text` to replace, and what goes there.
    pub fn rollback(&self, change: &LineChange, text: &str) -> (Range<usize>, String) {
        let starts: Vec<usize> =
            [0].into_iter().chain(text.match_indices('\n').map(|(position, _)| position + 1)).collect();
        // without the ending
        let end_of = |line: usize| starts.get(line + 1).map_or(text.len(), |next| next - 1);
        let old: String = self.lines_of(change).join("\n");
        let after: &Range<usize> = &change.after;
        match change.kind() {
            LineChangeKind::Modified => (starts[after.start]..end_of(after.end - 1), old),
            LineChangeKind::Deleted => match starts.get(after.start) {
                Some(&start) => (start..start, format!("{old}\n")),
                None => (text.len()..text.len(), format!("\n{old}")),
            },
            LineChangeKind::Added => match starts.get(after.end) {
                Some(&next) => (starts[after.start]..next, String::new()),
                // the ending before them goes along
                None => (starts[after.start].saturating_sub(1)..text.len(), String::new()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn committed(text: &str) -> Committed {
        Committed { version: Version::Blob(gix::ObjectId::null(gix::hash::Kind::Sha1)), text: text.into() }
    }

    #[test]
    fn changes_tell_what_happened_to_the_lines() {
        let old: Committed = committed("a\nb\nc\nd\ne\n");
        let changes: Vec<LineChange> = old.changes("a\nB\nc\ne\nnew\n");
        assert_eq!(changes, [
            LineChange { before: 1..2, after: 1..2 },
            LineChange { before: 3..4, after: 3..3 },
            LineChange { before: 5..5, after: 4..5 },
        ]);
        let kinds: Vec<LineChangeKind> = changes.iter().map(LineChange::kind).collect();
        assert_eq!(kinds, [LineChangeKind::Modified, LineChangeKind::Deleted, LineChangeKind::Added]);
        assert!(changes[1].touches(2) && changes[1].touches(3) && !changes[1].touches(4));
    }

    #[test]
    fn lines_that_did_not_change_know_where_they_come_from() {
        let changes: Vec<LineChange> = between("a\nb\nc\nd\ne", "new\na\nB\nc\ne\nlast");
        let places: Vec<Option<usize>> = (0..6).map(|line| line_before(&changes, line)).collect();
        assert_eq!(places, [None, Some(0), None, Some(2), Some(4), None]);
        assert_eq!(line_before(&[], 7), Some(7));
    }

    #[test]
    fn line_endings_are_not_changes() {
        assert_eq!(committed("a\nb\n").changes("a\r\nb\r\n"), []);
    }

    #[test]
    fn each_change_can_be_taken_back_alone() {
        let texts: [(&str, &str); 8] = [
            ("a\nb\nc\nd\ne\n", "a\nB\nc\ne\nnew\n"),
            ("a\nb", "a"),
            ("a", "a\nb"),
            ("a\nb\n", ""),
            ("", "a\nb\n"),
            ("a\nb\nc", "b\nc\nd"),
            ("one\n", "one"),
            ("é\nb\n", "é\nà\nü\nb\n"),
        ];
        for (old, new) in texts {
            let base: Committed = committed(old);
            let mut text: String = new.into();
            // the others keep their place when starting from the end
            for change in base.changes(new).iter().rev() {
                let (range, replacement): (Range<usize>, String) = base.rollback(change, &text);
                text.replace_range(range, &replacement);
            }
            assert_eq!(text, old, "from {new:?}");
        }
    }
}
