//! Commit that each line of a file comes from. Git tells the most recent ones first, so they are given as they come.

use super::command;
use anyhow::Result;
use gix::ObjectId;
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::path::Path;
use std::time::{Duration, Instant};

/// Time between two reports, so that a long history does not draw the text for each of its commits.
const REPORT_DELAY: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub id: ObjectId,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

/// What was found since the last report. Lines name their commit by its rank among all the ones reported.
#[derive(Clone, Debug, Default)]
pub struct Findings {
    origins: Vec<Origin>,
    lines: Vec<(Range<usize>, u32)>,
}

/// Lines of a file, as far as they are known.
#[derive(Clone, Debug, Default)]
pub struct Blame {
    origins: Vec<Origin>,
    /// Rank of the commit of each line.
    lines: Vec<Option<u32>>,
    /// Among the times of all the commits, from 0 for the oldest to 1.
    ages: Vec<f32>,
}

impl Blame {
    pub fn add(&mut self, findings: Findings) {
        for (lines, origin) in findings.lines {
            if self.lines.len() < lines.end {
                self.lines.resize(lines.end, None);
            }
            self.lines[lines].fill(Some(origin));
        }
        if findings.origins.is_empty() { return; }
        self.origins.extend(findings.origins);
        let mut times: Vec<i64> = self.origins.iter().map(|origin| origin.time).collect();
        times.sort_unstable();
        times.dedup();
        let last: f32 = (times.len() - 1).max(1) as f32;
        let age_of = |origin: &Origin| match times.len() {
            1 => 1.,
            _ => times.partition_point(|time| *time < origin.time) as f32 / last,
        };
        self.ages = self.origins.iter().map(age_of).collect();
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Rank of the commit of a line, counted from zero.
    pub fn origin_of(&self, line: usize) -> Option<u32> {
        *self.lines.get(line)?
    }

    pub fn origin(&self, rank: u32) -> Option<&Origin> {
        self.origins.get(rank as usize)
    }

    /// From 0 for the oldest commit of the file to 1 for the latest.
    pub fn freshness(&self, rank: u32) -> f32 {
        self.ages.get(rank as usize).copied().unwrap_or_default()
    }
}

/// Version of a file whose lines are looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The current one when there is none.
    pub commit: Option<ObjectId>,
    /// Names that the file can have there, the most likely first. A renamed file has two: its status can be late, and
    /// tell about a rename that is committed since.
    pub names: Vec<String>,
}

/// Reads a version, under the first of its names that exists there. Stops as soon as `report` returns false.
pub fn read(workdir: &Path, target: &Target, mut report: impl FnMut(Findings) -> bool) -> Result<()> {
    let Some((last, others)) = target.names.split_last() else { return Ok(()) };
    let commit: String = target.commit.map_or_else(|| "HEAD".to_owned(), |id| id.to_string());
    let is_committed = |name: &&String| command::read(workdir, &["cat-file", "-e", &format!("{commit}:{name}")]).is_ok();
    let path: &str = others.iter().find(is_committed).unwrap_or(last);
    let mut reader: Reader = Reader::default();
    let mut reported: Instant = Instant::now();
    let args: [&str; 5] = ["blame", "--incremental", &commit, "--", path];
    let is_done: bool = command::read_lines(workdir, &args, |line| {
        reader.push(line);
        // only whole records: the details of a commit come after its lines
        if reader.is_open || reported.elapsed() < REPORT_DELAY { return true; }
        reported = Instant::now();
        report(std::mem::take(&mut reader.found))
    })?;
    if is_done {
        report(reader.found);
    }
    Ok(())
}

/// Records of `git blame --incremental`: a hash with its lines, then what is known of the commit the first time it shows.
#[derive(Default)]
struct Reader {
    found: Findings,
    ranks: FxHashMap<ObjectId, u32>,
    is_open: bool,
}

impl Reader {
    fn push(&mut self, line: &str) {
        let (key, value): (&str, &str) = line.split_once(' ').unwrap_or((line, ""));
        if !self.is_open {
            self.is_open = self.start(key, value).is_some();
            return;
        }
        // the last header of every record
        if key == "filename" {
            self.is_open = false;
            return;
        }
        let Some(origin) = self.found.origins.last_mut() else { return };
        match key {
            "author" => origin.author = value.to_owned(),
            "author-time" => origin.time = value.parse().unwrap_or_default(),
            "summary" => origin.subject = value.to_owned(),
            _ => {}
        }
    }

    /// `<hash> <line in the commit> <line in the file> <count>`, lines counted from one.
    fn start(&mut self, hash: &str, places: &str) -> Option<()> {
        let id: ObjectId = ObjectId::from_hex(hash.as_bytes()).ok()?;
        let mut places = places.split(' ').skip(1).map(str::parse::<usize>);
        let (first, count): (usize, usize) = (places.next()?.ok()?.checked_sub(1)?, places.next()?.ok()?);
        let next: u32 = self.ranks.len() as u32;
        let rank: u32 = *self.ranks.entry(id).or_insert(next);
        if rank == next {
            self.found.origins.push(Origin { id, author: String::new(), time: 0, subject: String::new() });
        }
        self.found.lines.push((first..first + count, rank));
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_name_each_commit_once() {
        let (new, old): (String, String) = ("a".repeat(40), "b".repeat(40));
        let output: String = format!(
            "{new} 2 2 1\nauthor Ann Lee\nauthor-time 200\nsummary Fix it\nprevious {old} a.txt\nfilename a.txt\n\
             {old} 1 1 1\nauthor Bob\nauthor-time 100\nsummary filename is a word\nboundary\nfilename a.txt\n\
             {old} 2 3 2\nfilename a.txt\n",
        );
        let mut reader: Reader = Reader::default();
        output.lines().for_each(|line| reader.push(line));
        assert!(!reader.is_open);
        let mut blame: Blame = Blame::default();
        blame.add(reader.found);
        let lines: Vec<&str> =
            (0..4).map(|line| blame.origin(blame.origin_of(line).unwrap()).unwrap().subject.as_str()).collect();
        assert_eq!(lines, ["filename is a word", "Fix it", "filename is a word", "filename is a word"]);
        assert_eq!(blame.origin(0).unwrap().author, "Ann Lee");
        assert_eq!((blame.freshness(0), blame.freshness(1)), (1., 0.));
        assert_eq!(blame.origin_of(4), None);
    }
}
