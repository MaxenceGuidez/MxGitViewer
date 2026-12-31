//! Looks for a text in every file of the working tree, with or without the ones that Git ignores.

use super::text;
use crate::git::files;
use anyhow::Result;
use regex::{Regex, RegexBuilder};
use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Larger files are rarely written by someone.
const MAX_FILE_SIZE: u64 = 16 * 1024 * 1024;
/// More than anyone reads.
pub const MAX_LINES: usize = 5_000;
/// Bytes of a line that are kept, starting a little before what was found.
const MAX_LINE: usize = 300;
const BEFORE_MATCH: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundLine {
    /// From zero.
    pub number: usize,
    pub text: String,
    /// Bytes of the text that were looked for.
    pub ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFile {
    pub path: String,
    pub lines: Vec<FoundLine>,
}

/// Names of the files, asked to Git once for several searches: the ignored ones can take seconds.
#[derive(Default)]
pub struct Listing {
    files: Names,
    ignored: Names,
}

#[derive(Default)]
struct Names(Mutex<Option<Arc<Vec<String>>>>);

impl Names {
    /// A second search waits for the names that the first one is reading.
    fn get(&self, read: impl FnOnce() -> Result<Vec<String>>) -> Result<Arc<Vec<String>>> {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(names) = &*names { return Ok(names.clone()); }
        Ok(names.insert(Arc::new(read()?)).clone())
    }
}

/// Fails when it is not a valid expression.
pub fn pattern(words: &str, has_case: bool, is_whole_word: bool, is_expression: bool) -> Result<Regex> {
    let words: Cow<'_, str> = if is_expression { words.into() } else { regex::escape(words).into() };
    let words: String = if is_whole_word { format!(r"\b{{start-half}}(?:{words})\b{{end-half}}") } else { words.into_owned() };
    Ok(RegexBuilder::new(&words).case_insensitive(!has_case).multi_line(true).build()?)
}

/// Gives the files as they are found, in any order, from several threads. Returns whether there are more than it tells.
pub fn search(
    workdir: &Path,
    listing: &Listing,
    pattern: &Regex,
    has_ignored: bool,
    is_stopped: &AtomicBool,
    found: impl Fn(FoundFile) + Sync,
) -> Result<bool> {
    let count: AtomicUsize = AtomicUsize::new(0);
    let is_over = || is_stopped.load(Ordering::Relaxed) || count.load(Ordering::Relaxed) >= MAX_LINES;
    let look = |files: &[String]| look_in(files, workdir, pattern, &is_over, &|file| {
        count.fetch_add(file.lines.len(), Ordering::Relaxed);
        found(file);
    });
    look(&listing.files.get(|| files::read_files(workdir))?);
    // last, so that they never take the place of the others
    if has_ignored && !is_over() {
        look(&listing.ignored.get(|| files::read_ignored_files(workdir))?);
    }
    Ok(count.load(Ordering::Relaxed) >= MAX_LINES)
}

fn look_in(
    files: &[String],
    workdir: &Path,
    pattern: &Regex,
    is_over: &(dyn Fn() -> bool + Sync),
    found: &(dyn Fn(FoundFile) + Sync),
) {
    let next: AtomicUsize = AtomicUsize::new(0);
    // the interface needs one too
    let threads: usize = std::thread::available_parallelism().map_or(4, |count| count.get().saturating_sub(1)).clamp(1, 8);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if is_over() { return; }
                    let Some(content) = read(&workdir.join(path)) else { continue };
                    let lines: Vec<FoundLine> = lines_with(&content, pattern);
                    if !lines.is_empty() {
                        found(FoundFile { path: path.clone(), lines });
                    }
                }
            });
        }
    });
}

/// None for what is not a text.
fn read(path: &Path) -> Option<String> {
    let metadata: std::fs::Metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_SIZE { return None; }
    let content: Vec<u8> = std::fs::read(path).ok()?;
    let is_wide: bool = content.starts_with(&[0xFF, 0xFE]) || content.starts_with(&[0xFE, 0xFF]);
    if is_wide { return text::parse(&content).ok().map(|file| file.text); }
    if memchr::memchr(0, &content[..content.len().min(8000)]).is_some() { return None; }
    Some(String::from_utf8(content).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

fn lines_with(content: &str, pattern: &Regex) -> Vec<FoundLine> {
    let mut lines: Vec<FoundLine> = Vec::new();
    // line that was reached, with its place
    let (mut number, mut start, mut end): (usize, usize, usize) = (0, 0, 0);
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for found in pattern.find_iter(content).filter(|found| !found.is_empty()) {
        if found.start() >= end {
            push(&mut lines, number, &content[start..end], std::mem::take(&mut ranges));
            if lines.len() >= MAX_LINES { return lines; }
            number += memchr::memchr_iter(b'\n', &content.as_bytes()[start..found.start()]).count();
            start = memchr::memrchr(b'\n', &content.as_bytes()[..found.start()]).map_or(0, |before| before + 1);
            end = memchr::memchr(b'\n', &content.as_bytes()[found.start()..]).map_or(content.len(), |after| found.start() + after);
            // the end of a line can be found too
            end = end.max(found.start() + 1);
            while !content.is_char_boundary(end) {
                end += 1;
            }
        }
        ranges.push(found.start() - start..found.end().min(end) - start);
    }
    push(&mut lines, number, &content[start..end], ranges);
    lines
}

/// Keeps a line without the spaces around it, cut around what was found when it is long.
fn push(lines: &mut Vec<FoundLine>, number: usize, line: &str, ranges: Vec<Range<usize>>) {
    let Some(first) = ranges.first() else { return };
    let indent: usize = line.len() - line.trim_start().len();
    let mut from: usize = indent.min(first.start);
    let mut to: usize = line.trim_end().len().max(from);
    if to - from > MAX_LINE {
        if first.start - from > BEFORE_MATCH {
            from = line.floor_char_boundary(first.start - BEFORE_MATCH);
        }
        to = line.floor_char_boundary(to.min(from + MAX_LINE)).max(from);
    }
    let ranges = ranges.iter().map(|range| range.start.clamp(from, to) - from..range.end.clamp(from, to) - from);
    let ranges: Vec<Range<usize>> = ranges.filter(|range| !range.is_empty()).collect();
    lines.push(FoundLine { number, text: line[from..to].to_owned(), ranges });
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn found(content: &str, words: &str, options: [bool; 3]) -> Vec<(usize, String, Vec<Range<usize>>)> {
        let [has_case, is_whole_word, is_expression] = options;
        let pattern: Regex = pattern(words, has_case, is_whole_word, is_expression).unwrap();
        lines_with(content, &pattern).into_iter().map(|line| (line.number, line.text, line.ranges)).collect()
    }

    #[test]
    fn lines_are_found_once() {
        let content: &str = "one\r\n\tTwo two (x)\r\n\r\nété two";
        let all: Vec<(usize, String, Vec<Range<usize>>)> =
            vec![(1, "Two two (x)".into(), vec![0..3, 4..7]), (3, "été two".into(), vec![6..9])];
        assert_eq!(found(content, "two", [false; 3]), all);
        assert_eq!(found(content, "two", [true, false, false])[0].2, [4..7]);
        assert_eq!(found(content, "(x)", [false; 3]).len(), 1);
        assert_eq!(found(content, "É", [false; 3])[0].0, 3);
        assert_eq!(found(content, "tw", [false, true, false]), []);
        assert_eq!(found(content, "(x)", [false, true, false]).len(), 1);
        assert_eq!(found(content, "^\\w+$|x*", [false, false, true]).len(), 1);
        assert_eq!(found("a\nb\nc", "a\\nb", [false, false, true]), [(0, "a".into(), vec![0..1])]);
        assert_eq!(found("a\n\nb", "\\n", [false, false, true]).len(), 2);
        assert!(pattern("(", false, false, true).is_err());
    }

    #[test]
    fn long_lines_are_cut_around_the_first_one() {
        let content: String = format!("{}needle{}", "é".repeat(1000), "à".repeat(1000));
        let (_, text, ranges) = found(&content, "needle", [false; 3]).remove(0);
        assert!(text.len() <= MAX_LINE);
        assert_eq!(&text[ranges[0].clone()], "needle");
    }

    #[test]
    fn only_texts_are_read() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        std::fs::create_dir(folder.path().join("inside"))?;
        std::fs::write(folder.path().join("inside/a.txt"), "a needle\n")?;
        std::fs::write(folder.path().join("b.bin"), b"\0needle")?;
        let wide: Vec<u8> = "\u{feff}needle".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(folder.path().join("c.txt"), wide)?;
        let files: std::sync::Mutex<Vec<String>> = Default::default();
        let search = |is_stopped: bool| {
            let add = |file: FoundFile| files.lock().unwrap().push(file.path);
            let pattern: Regex = pattern("NEEDLE", false, false, false)?;
            search(folder.path(), &Listing::default(), &pattern, true, &AtomicBool::new(is_stopped), add)
        };
        assert!(!search(true)? && files.lock().unwrap().is_empty());
        assert!(!search(false)?);
        let mut files: Vec<String> = files.into_inner()?;
        files.sort();
        assert_eq!(files, ["c.txt", "inside/a.txt"]);
        Ok(())
    }
}
