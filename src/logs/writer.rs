//! Puts the lines in the file of their day, and deletes the old ones.

use super::mask::masked;
use super::{Entry, Kind, files};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

/// Over this, a day only keeps warnings and errors.
const MAX_SIZE: u64 = 20_000_000;
/// Over this, it only keeps crashes.
const MAX_FAILURES_SIZE: u64 = 2 * MAX_SIZE;
/// Longest text of a line, in bytes. Git can answer with whole files.
const MAX_TEXT: usize = 16_000;
/// Development builds open beside the installed application, and each one looks after its own sessions.
const SESSION: &str = if cfg!(debug_assertions) { "dev-running" } else { "running" };

pub fn file_of(directory: &Path, date: Date) -> PathBuf {
    directory.join(format!("{date}.log"))
}

/// Day of a file, None for anything else.
pub fn day_of(name: &str) -> Option<Date> {
    let date: Date = name.strip_suffix(".log")?.parse().ok()?;
    (format!("{date}.log") == name).then_some(date)
}

fn local(time: Timestamp) -> ZonedDateTime {
    time.to_zoned_datetime(TimeZone::system())
}

fn push_line(lines: &mut String, time: &ZonedDateTime, kind: Kind, text: &str) {
    let _ = write!(
        lines,
        "{:02}:{:02}:{:02}.{:03} {:>5} {:<6} ",
        time.hour(),
        time.minute(),
        time.second(),
        time.millisecond(),
        std::process::id(),
        kind.word(),
    );
    let masked = masked(text);
    let kept: &str = &masked[..masked.floor_char_boundary(MAX_TEXT)];
    for (index, line) in kept.trim_end().lines().enumerate() {
        if index > 0 {
            lines.push_str("\n    ");
        }
        // colors of a terminal, or anything that would break the line
        lines.extend(line.chars().filter(|character| !character.is_control() || *character == '\t'));
    }
    if kept.len() < masked.len() {
        let _ = write!(lines, "\n    … {} more bytes", masked.len() - kept.len());
    }
    lines.push('\n');
}

fn append(directory: &Path, date: Date, lines: &str) -> std::io::Result<()> {
    // opened each time, so that it can be deleted, moved or locked by anything between two writes
    OpenOptions::new().create(true).append(true).open(file_of(directory, date))?.write_all(lines.as_bytes())
}

/// Writes a line at once, from any thread. Everything else goes through the queue.
pub fn write_now(directory: &Path, kind: Kind, text: &str) {
    let time: ZonedDateTime = local(Timestamp::now());
    let mut line: String = String::new();
    push_line(&mut line, &time, kind, text);
    let _ = std::fs::create_dir_all(directory);
    let _ = append(directory, time.date(), &line);
}

pub struct Writer {
    directory: PathBuf,
    /// Days of files to keep, once the settings are read.
    days: Option<u16>,
    /// Day of the last line that was written.
    date: Option<Date>,
    /// Exists for as long as the application runs. The system unlocks it, however the application ends.
    session: Option<File>,
    /// Last line, and how many times it came again since.
    last: Option<(Kind, String)>,
    repeats: u32,
    /// Lines that a full disk or a locked file refused.
    refused: usize,
    is_full: bool,
}

impl Writer {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory, days: None, date: None, session: None, last: None, repeats: 0, refused: 0, is_full: false }
    }

    /// Writes how the application starts. Returns whether the session before did not end as it should.
    pub fn open(&mut self, started: Timestamp) -> bool {
        let guard: MutexGuard<'_, ()> = files();
        let _ = std::fs::create_dir_all(&self.directory);
        let crashed: Vec<String> = self.take_crashed();
        self.mark();
        drop(guard);
        let has_crashed: bool = !crashed.is_empty();
        self.write(crashed.into_iter().map(|session| Entry {
            time: started,
            kind: Kind::Crash,
            text: format!("MxGitViewer {session} closed unexpectedly"),
        }));
        has_crashed
    }

    /// Tells the next session that this one is there. It says so until it is deleted.
    fn mark(&mut self) {
        let started: String = local(Timestamp::now()).strftime("%Y-%m-%d %H:%M:%S").to_string();
        let mark: PathBuf = self.directory.join(format!("{}.starting", std::process::id()));
        let session = || -> std::io::Result<File> {
            let mut file: File = File::create(&mark)?;
            write!(file, "{}, open since {started},", env!("CARGO_PKG_VERSION"))?;
            // the others only look at it once it is locked
            file.lock()?;
            std::fs::rename(&mark, mark.with_extension(SESSION))?;
            Ok(file)
        };
        self.session = session().ok();
    }

    /// What is left by the sessions that are over, without having said so.
    fn take_crashed(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.directory) else { return Vec::new() };
        let take = |path: PathBuf| -> Option<String> {
            if path.extension()? != SESSION { return None; }
            let mut file: File = OpenOptions::new().read(true).write(true).open(&path).ok()?;
            file.try_lock().ok()?;
            let mut text: String = String::new();
            let is_read: bool = file.read_to_string(&mut text).is_ok_and(|_| text.contains("open since"));
            std::fs::remove_file(&path).ok()?;
            // the computer can stop before the disk has it
            Some(if is_read { text } else { "of the last session".into() })
        };
        entries.flatten().filter_map(|entry| take(entry.path())).collect()
    }

    pub fn keep(&mut self, days: u16) {
        self.days = Some(days);
        self.clean(local(Timestamp::now()).date());
    }

    fn clean(&self, today: Date) {
        let Some(days) = self.days else { return };
        let _guard: MutexGuard<'_, ()> = files();
        let Ok(entries) = std::fs::read_dir(&self.directory) else { return };
        for entry in entries.flatten() {
            let date: Option<Date> = entry.file_name().to_str().and_then(day_of);
            if date.is_some_and(|date| is_old(date, today, days)) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub fn write(&mut self, entries: impl IntoIterator<Item = Entry>) {
        let mut lines: String = String::new();
        for Entry { time, kind, text } in entries {
            if self.last.as_ref().is_some_and(|(last, repeated)| *last == kind && *repeated == text) {
                self.repeats += 1;
                continue;
            }
            let time: ZonedDateTime = local(time);
            self.push_repeats(&mut lines, &time);
            // a line belongs to the day it was made, even when it is written after midnight
            if self.date != Some(time.date()) {
                self.append(&mut lines);
                self.turn_to(time.date(), &time, &mut lines);
            }
            if self.has_room_for(kind) {
                push_line(&mut lines, &time, kind, &text);
            }
            self.last = Some((kind, text));
        }
        self.append(&mut lines);
    }

    /// Writes how many times the last line came again, without waiting for another one.
    pub fn write_repeats(&mut self) {
        let mut lines: String = String::new();
        self.push_repeats(&mut lines, &local(Timestamp::now()));
        self.append(&mut lines);
    }

    fn push_repeats(&mut self, lines: &mut String, time: &ZonedDateTime) {
        let repeats: u32 = std::mem::take(&mut self.repeats);
        if repeats == 0 || self.date.is_none() { return; }
        let Some(kind) = self.last.as_ref().map(|(kind, _)| *kind) else { return };
        if !self.has_room_for(kind) { return; }
        let times: &str = if repeats == 1 { "time" } else { "times" };
        push_line(lines, time, kind, &format!("Same as above, {repeats} more {times}"));
    }

    /// Goes on in the file of another day, which says which application wrote it.
    fn turn_to(&mut self, date: Date, time: &ZonedDateTime, lines: &mut String) {
        let build: &str = if cfg!(debug_assertions) { ", development build" } else { "" };
        let verb: &str = if self.date.is_some() { "still open" } else { "started" };
        let version: &str = env!("CARGO_PKG_VERSION");
        self.date = Some(date);
        self.is_full = false;
        // the last line can be cut, by a computer that stopped
        if !std::fs::metadata(file_of(&self.directory, date)).map_or(true, |file| file.len() == 0) {
            lines.push('\n');
        }
        let text: String =
            format!("MxGitViewer {version} {verb} on {date}, UTC{}, {}{build}", time.strftime("%:z"), super::crash::system());
        push_line(lines, time, Kind::Start, &text);
        self.clean(date);
    }

    /// Whether the file of the day can still grow by a line of this kind.
    fn has_room_for(&mut self, kind: Kind) -> bool {
        !self.is_full || kind == Kind::Crash || (matches!(kind, Kind::Warning | Kind::Error) && !self.is_overfull())
    }

    fn size(&self) -> u64 {
        let size = |date: Date| std::fs::metadata(file_of(&self.directory, date)).ok().map(|file| file.len());
        self.date.and_then(size).unwrap_or_default()
    }

    fn is_overfull(&self) -> bool {
        self.size() > MAX_FAILURES_SIZE
    }

    fn append(&mut self, lines: &mut String) {
        let Some(date) = self.date.filter(|_| !lines.is_empty()) else { return };
        let guard: MutexGuard<'_, ()> = files();
        if !self.directory.exists() {
            // deleted while the application runs, along with the mark of this session
            let _ = std::fs::create_dir_all(&self.directory);
            self.mark();
        }
        if self.refused > 0 {
            let text: String = format!("{} writes were refused before this one", self.refused);
            push_line(lines, &local(Timestamp::now()), Kind::Warning, &text);
        }
        match append(&self.directory, date, lines) {
            Ok(()) => self.refused = 0,
            Err(_) => self.refused += 1,
        }
        lines.clear();
        if !self.is_full && self.size() > MAX_SIZE {
            self.is_full = true;
            let limit: u64 = MAX_SIZE / 1_000_000;
            push_line(lines, &local(Timestamp::now()), Kind::Warning, &format!("{limit} MB today: only warnings and errors from now on"));
            let _ = append(&self.directory, date, lines);
            lines.clear();
        }
        drop(guard);
    }

    /// Ends the session as it should.
    pub fn close(&mut self) {
        self.write_repeats();
        if self.session.take().is_some() {
            let _ = std::fs::remove_file(self.directory.join(format!("{}.{SESSION}", std::process::id())));
        }
    }
}

fn is_old(date: Date, today: Date, days: u16) -> bool {
    (today - date).get_days() >= i32::from(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use jiff::ToSpan as _;

    fn entry(time: Timestamp, kind: Kind, text: &str) -> Entry {
        Entry { time, kind, text: text.into() }
    }

    fn at(date: Date, hour: i8, minute: i8, second: i8) -> Timestamp {
        date.at(hour, minute, second, 999_000_000).to_zoned_datetime(TimeZone::system()).unwrap().timestamp()
    }

    fn day(year: i16, month: i8, day: i8) -> Date {
        jiff::civil::date(year, month, day)
    }

    /// Texts of a file, without their time and process.
    fn texts(directory: &Path, date: Date) -> Vec<String> {
        let text: String = std::fs::read_to_string(file_of(directory, date)).unwrap_or_default();
        text.lines().filter(|line| !line.is_empty()).map(|line| line.get(19..).unwrap_or(line).to_owned()).collect()
    }

    #[test]
    fn lines_go_to_the_file_of_their_day() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let mut writer: Writer = Writer::new(folder.path().join("logs"));
        let (last, first): (Date, Date) = (day(2026, 12, 31), day(2027, 1, 1));
        // written together, once midnight has passed
        writer.write([
            entry(at(last, 23, 59, 58), Kind::Action, "Push"),
            entry(at(last, 23, 59, 59), Kind::Git, "git push"),
            entry(at(first, 0, 0, 0), Kind::Info, "Pushed"),
        ]);
        let old: Vec<String> = texts(&writer.directory, last);
        assert!(old[0].starts_with("START  MxGitViewer") && old[0].contains("started on 2026-12-31"), "{old:?}");
        assert_eq!(old[1..], ["ACTION Push", "GIT    git push"]);
        let new: Vec<String> = texts(&writer.directory, first);
        assert!(new[0].contains("still open on 2027-01-01"), "{new:?}");
        assert_eq!(new[1..], ["INFO   Pushed"]);
        // the clock was set back
        writer.write([entry(at(last, 12, 0, 0), Kind::Info, "Back")]);
        assert_eq!(texts(&writer.directory, last).last().map(String::as_str), Some("INFO   Back"));
        Ok(())
    }

    #[test]
    fn old_files_are_deleted_and_nothing_else() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let today: Date = local(Timestamp::now()).date();
        let ages: [i32; 4] = [0, 29, 30, 400];
        for age in ages {
            std::fs::write(file_of(folder.path(), today - age.days()), "")?;
        }
        for name in ["notes.log", "2020-01-01.txt", "2020-1-1.log"] {
            std::fs::write(folder.path().join(name), "")?;
        }
        let mut writer: Writer = Writer::new(folder.path().to_owned());
        writer.keep(30);
        let is_there = |age: i32| file_of(folder.path(), today - age.days()).exists();
        assert_eq!(ages.map(is_there), [true, true, false, false]);
        assert_eq!(std::fs::read_dir(folder.path())?.count(), 5);
        // the next day takes one more away
        writer.write([entry(at(today + 1.day(), 0, 0, 1), Kind::Info, "Tomorrow")]);
        assert_eq!([0, 29].map(is_there), [true, false]);
        Ok(())
    }

    #[test]
    fn a_folder_that_is_deleted_comes_back() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let mut writer: Writer = Writer::new(folder.path().join("logs"));
        assert!(!writer.open(Timestamp::now()));
        writer.write([entry(Timestamp::now(), Kind::Info, "Before")]);
        std::fs::remove_dir_all(&writer.directory)?;
        writer.write([entry(Timestamp::now(), Kind::Info, "After")]);
        let today: Date = local(Timestamp::now()).date();
        assert_eq!(texts(&writer.directory, today), ["INFO   After"]);
        assert_eq!(std::fs::read_dir(&writer.directory)?.count(), 2, "with the mark of the session");
        Ok(())
    }

    #[test]
    fn a_session_without_an_end_is_told_once() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let mut first: Writer = Writer::new(folder.path().to_owned());
        assert!(!first.open(Timestamp::now()));
        // still running
        let second: Writer = Writer::new(folder.path().to_owned());
        assert!(second.take_crashed().is_empty());
        // gone without a word
        drop(first);
        let crashed: Vec<String> = second.take_crashed();
        assert_eq!(crashed.len(), 1);
        assert!(crashed[0].starts_with(env!("CARGO_PKG_VERSION")), "{crashed:?}");
        assert!(second.take_crashed().is_empty());
        let mut third: Writer = Writer::new(folder.path().to_owned());
        assert!(!third.open(Timestamp::now()));
        third.close();
        assert!(second.take_crashed().is_empty());
        Ok(())
    }

    #[test]
    fn repeated_lines_are_counted() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let mut writer: Writer = Writer::new(folder.path().to_owned());
        let now: Timestamp = at(day(2026, 12, 30), 12, 0, 0);
        writer.write((0..500).map(|_| entry(now, Kind::Warning, "Lost")));
        writer.write([entry(now, Kind::Info, "Found")]);
        let texts: Vec<String> = texts(folder.path(), day(2026, 12, 30));
        assert_eq!(texts[1..], ["WARN   Lost", "WARN   Same as above, 499 more times", "INFO   Found"]);
        Ok(())
    }

    #[test]
    fn texts_stay_in_their_entry() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let mut writer: Writer = Writer::new(folder.path().to_owned());
        let now: Timestamp = at(day(2026, 12, 30), 12, 0, 0);
        writer.write([
            entry(now, Kind::Error, "fatal: \u{1b}[31mno\r\nhint: https://a:b@c/d\n"),
            entry(now, Kind::Git, &"é".repeat(MAX_TEXT)),
        ]);
        let text: String = std::fs::read_to_string(file_of(folder.path(), day(2026, 12, 30)))?;
        assert!(text.contains("ERROR  fatal: [31mno\n    hint: https://a:•••@c/d\n"), "{text}");
        assert!(text.ends_with(&format!("\n    … {MAX_TEXT} more bytes\n")));
        Ok(())
    }

    #[test]
    fn a_day_stops_growing() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let date: Date = day(2026, 12, 30);
        let now: Timestamp = at(date, 12, 0, 0);
        let mut writer: Writer = Writer::new(folder.path().to_owned());
        File::create(file_of(folder.path(), date))?.set_len(MAX_SIZE)?;
        writer.write([entry(now, Kind::Info, "Last one")]);
        let size: u64 = writer.size();
        writer.write([entry(now, Kind::Info, "Too much"), entry(now, Kind::Action, "Same")]);
        assert_eq!(writer.size(), size);
        writer.write([entry(now, Kind::Error, "Kept")]);
        assert!(writer.size() > size);
        File::options().write(true).open(file_of(folder.path(), date))?.set_len(MAX_FAILURES_SIZE + 1)?;
        writer.write([entry(now, Kind::Error, "Too much too")]);
        assert_eq!(writer.size(), MAX_FAILURES_SIZE + 1);
        writer.write([entry(now, Kind::Crash, "Kept")]);
        assert!(writer.size() > MAX_FAILURES_SIZE + 1);
        // another day starts from nothing
        writer.write([entry(at(date + 1.day(), 0, 0, 0), Kind::Info, "Room")]);
        assert_eq!(texts(folder.path(), date + 1.day()).len(), 2);
        Ok(())
    }
}
