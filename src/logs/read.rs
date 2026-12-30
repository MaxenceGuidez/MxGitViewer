//! Reads the files again, to show them.

use super::writer::{day_of, file_of};
use super::Kind;
use jiff::civil::Date;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::Range;
use std::path::Path;

/// Characters of the time, `10:14:03.512`.
const TIME: usize = 12;
/// Before the text of a line: time, process and kind. The process can be longer.
const PROCESS_AT: usize = TIME + 1;

/// Days that have a file, the last one first.
pub fn days(directory: &Path) -> Vec<Date> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Vec::new() };
    let mut days: Vec<Date> =
        entries.flatten().filter_map(|entry| entry.file_name().to_str().and_then(day_of)).collect();
    days.sort_unstable_by(|first, second| second.cmp(first));
    days
}

/// Bytes that all the files take.
pub fn weight(directory: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(directory) else { return 0 };
    entries.flatten().filter_map(|entry| entry.metadata().ok()).map(|file| file.len()).sum()
}

#[derive(Clone, Copy, Debug)]
pub struct Line {
    start: u32,
    end: u32,
    /// Of the text, after the time and the rest.
    text: u32,
    pub process: u32,
    pub kind: Kind,
    /// Otherwise it goes on with the text of the line before.
    pub is_first: bool,
}

/// What happened on a day.
#[derive(Clone, Debug)]
pub struct Day {
    pub date: Date,
    content: String,
    pub lines: Vec<Line>,
    /// Entries of each kind, in the order of `Kind::ALL`.
    counts: [usize; Kind::ALL.len()],
    /// Several applications wrote at the same time.
    pub is_shared: bool,
    /// Bytes of the file that were read.
    read: u64,
}

impl Day {
    pub fn read(directory: &Path, date: Date) -> Self {
        let mut day: Self =
            Self { date, content: String::new(), lines: Vec::new(), counts: Default::default(), is_shared: false, read: 0 };
        if let Some((content, end)) = read_from(directory, date, 0) {
            day.extend(&content, end);
        }
        day
    }

    /// What was written since the last read. None when the file is another one.
    pub fn read_more(directory: &Path, date: Date, read: u64) -> Option<(String, u64)> {
        let size: u64 = std::fs::metadata(file_of(directory, date)).map_or(0, |file| file.len());
        if size < read { return None; }
        if size == read { return Some((String::new(), read)); }
        read_from(directory, date, read)
    }

    pub fn end(&self) -> u64 {
        self.read
    }

    pub fn extend(&mut self, content: &str, end: u64) {
        self.read = end;
        for line in content.lines() {
            // a computer that stops leaves zeros in place of what it did not write
            let line: &str = line.trim_matches('\0');
            if line.trim().is_empty() || self.content.len() + line.len() > u32::MAX as usize { continue; }
            let start: usize = self.content.len();
            self.content.push_str(line);
            let (process, kind, text, is_first): (u32, Kind, usize, bool) = match parse(line) {
                Some((process, kind, text)) => (process, kind, text, true),
                None => {
                    let (process, kind) = self.lines.last().map_or((0, Kind::Info), |last| (last.process, last.kind));
                    (process, kind, 0, self.lines.is_empty())
                }
            };
            if is_first {
                self.counts[kind as usize] += 1;
                let last: u32 = self.lines.last().map_or(process, |last| last.process);
                // one that starts after another is over does not come back
                self.is_shared |= last != process && self.lines.iter().any(|line| line.process == process);
            }
            self.lines.push(Line {
                start: start as u32,
                end: self.content.len() as u32,
                text: (start + text) as u32,
                process,
                kind,
                is_first,
            });
        }
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.counts[kind as usize]
    }

    /// Time to the millisecond, for the first line of an entry.
    pub fn time(&self, line: usize) -> &str {
        let Line { start, text, .. } = self.lines[line];
        if text == start { return ""; }
        &self.content[start as usize..start as usize + TIME]
    }

    pub fn text(&self, line: usize) -> &str {
        let Line { text, end, .. } = self.lines[line];
        &self.content[text as usize..end as usize]
    }

    /// Lines of the entry that has this one.
    pub fn entry(&self, line: usize) -> Range<usize> {
        let start: usize = (0..=line).rev().find(|&line| self.lines[line].is_first).unwrap_or(0);
        let end: usize = (line + 1..self.lines.len()).find(|&line| self.lines[line].is_first).unwrap_or(self.lines.len());
        start..end
    }

    /// Lines from one of them, as they are in the file.
    pub fn copy(&self, lines: impl IntoIterator<Item = usize>) -> String {
        let mut text: String = String::new();
        for line in lines {
            let Line { start, end, .. } = self.lines[line];
            text.push_str(&self.content[start as usize..end as usize]);
            text.push('\n');
        }
        text
    }

    /// Lines from this one on whose entry is of one of the kinds, and has every word. The words are in lowercase.
    pub fn matching(&self, from: usize, kinds: &[Kind], query: &str) -> Vec<u32> {
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut found: Vec<u32> = Vec::new();
        let mut start: usize = from;
        while start < self.lines.len() {
            let entry: Range<usize> = start..self.entry(start).end;
            start = entry.end;
            if !kinds.contains(&self.lines[entry.start].kind) { continue; }
            let has_words = || {
                let (first, last): (Line, Line) = (self.lines[entry.start], self.lines[entry.end - 1]);
                let text: String = self.content[first.start as usize..last.end as usize].to_lowercase();
                words.iter().all(|word| text.contains(word))
            };
            if words.is_empty() || has_words() {
                found.extend(entry.start as u32..entry.end as u32);
            }
        }
        found
    }
}

/// Whole lines from a place of the file, and where they end.
fn read_from(directory: &Path, date: Date, start: u64) -> Option<(String, u64)> {
    let mut file: File = File::open(file_of(directory, date)).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes: Vec<u8> = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    // the rest is still being written
    bytes.truncate(memchr::memrchr(b'\n', &bytes).map_or(0, |last| last + 1));
    let end: u64 = start + bytes.len() as u64;
    let text: String =
        String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    Some((text, end))
}

/// Process, kind and place of the text of a line that starts an entry.
fn parse(line: &str) -> Option<(u32, Kind, usize)> {
    let bytes: &[u8] = line.as_bytes();
    let is_time: bool = bytes.len() > PROCESS_AT
        && bytes[..TIME].iter().enumerate().all(|(index, byte)| match index {
            2 | 5 => *byte == b':',
            8 => *byte == b'.',
            _ => byte.is_ascii_digit(),
        })
        && bytes[TIME] == b' ';
    if !is_time { return None; }
    let rest: &str = line[PROCESS_AT..].trim_start();
    let (process, rest): (&str, &str) = rest.split_once(' ')?;
    let word: &str = rest.split(' ').next()?;
    let kind: Kind = Kind::ALL.into_iter().find(|kind| kind.word() == word)?;
    let text: &str = rest[word.len()..].trim_start();
    Some((process.parse().ok()?, kind, line.len() - text.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    const FILE: &str = "\n10:00:00.000  1234 START  MxGitViewer\n10:00:00.001  1234 ACTION Push\n\
        10:00:00.002  1234 ERROR  git push failed\n    fatal: no\n    hint: pull\n10:00:01.000 123456 GIT    git status\n";

    fn read(content: &[u8]) -> Result<(tempfile::TempDir, Day)> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let date: Date = jiff::civil::date(2026, 12, 30);
        std::fs::write(file_of(folder.path(), date), content)?;
        let day: Day = Day::read(folder.path(), date);
        Ok((folder, day))
    }

    #[test]
    fn lines_are_read_back() -> Result<()> {
        let (_folder, day): (tempfile::TempDir, Day) = read(FILE.as_bytes())?;
        assert_eq!(day.lines.len(), 6);
        assert_eq!((day.time(1), day.text(1), day.lines[1].kind), ("10:00:00.001", "Push", Kind::Action));
        assert_eq!((day.time(3), day.text(3), day.lines[3].kind), ("", "    fatal: no", Kind::Error));
        assert_eq!((day.text(5), day.lines[5].process), ("git status", 123_456));
        assert_eq!([Kind::Error, Kind::Git, Kind::Crash].map(|kind| day.count(kind)), [1, 1, 0]);
        assert_eq!((day.entry(4), day.entry(0), day.entry(5)), (2..5, 0..1, 5..6));
        assert_eq!(day.copy(2..4), "10:00:00.002  1234 ERROR  git push failed\n    fatal: no\n");
        assert!(!day.is_shared);
        Ok(())
    }

    #[test]
    fn entries_are_found_whole() -> Result<()> {
        let (_folder, day): (tempfile::TempDir, Day) = read(FILE.as_bytes())?;
        assert_eq!(day.matching(0, &Kind::ALL, ""), [0, 1, 2, 3, 4, 5]);
        assert_eq!(day.matching(0, &[Kind::Error, Kind::Crash], ""), [2, 3, 4]);
        assert_eq!(day.matching(0, &Kind::ALL, "hint push"), [2, 3, 4]);
        assert_eq!(day.matching(0, &[Kind::Action], "status"), [0; 0]);
        assert_eq!(day.matching(5, &Kind::ALL, ""), [5]);
        Ok(())
    }

    #[test]
    fn new_lines_are_read_alone_once_they_are_whole() -> Result<()> {
        let (folder, mut day): (tempfile::TempDir, Day) = read(FILE.as_bytes())?;
        let file: std::path::PathBuf = file_of(folder.path(), day.date);
        std::fs::write(&file, format!("{FILE}10:00:02.000  1234 INFO   Done\n10:00:03.0"))?;
        let (content, end): (String, u64) = Day::read_more(folder.path(), day.date, day.end()).unwrap();
        day.extend(&content, end);
        assert_eq!((day.lines.len(), day.text(6), day.is_shared), (7, "Done", true));
        assert_eq!(day.end(), (FILE.len() + "10:00:02.000  1234 INFO   Done\n".len()) as u64);
        // cleared meanwhile
        std::fs::write(&file, "")?;
        assert!(Day::read_more(folder.path(), day.date, day.end()).is_none());
        Ok(())
    }

    #[test]
    fn damaged_files_are_still_read() -> Result<()> {
        let mut content: Vec<u8> = b"not a line\n\xff\xfe\n".to_vec();
        content.extend([0; 64]);
        content.extend(b"\n10:00:00.000  1234 NOISE  x\n10:00:00.000  1234 WARN   \xffok\n");
        let (_folder, day): (tempfile::TempDir, Day) = read(&content)?;
        assert_eq!((day.lines.len(), day.count(Kind::Warning), day.time(0)), (4, 1, ""));
        assert_eq!(day.text(3), "\u{fffd}ok");
        Ok(())
    }

    #[test]
    fn days_come_from_the_names() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        for name in ["2026-12-30.log", "2027-01-01.log", "2026-02-31.log", "18244.running"] {
            std::fs::write(folder.path().join(name), "ab")?;
        }
        assert_eq!(days(folder.path()), [jiff::civil::date(2027, 1, 1), jiff::civil::date(2026, 12, 30)]);
        assert_eq!(weight(folder.path()), 8);
        assert!(days(&folder.path().join("none")).is_empty());
        Ok(())
    }
}
