//! Changes and commits written in a file, to send them without a server.

use super::command;
use super::rewrite::{Outcome, with_backup};
use anyhow::{Context as _, Result, ensure};
use gix::ObjectId;
use std::io::Write as _;
use std::path::Path;

/// Same text whatever the settings of the user, so that any Git can read it.
const FORMAT: [&str; 7] =
    ["--binary", "--full-index", "--no-ext-diff", "--no-textconv", "--no-color", "--src-prefix=a/", "--dst-prefix=b/"];

/// Largest patch that is read.
const MAX_SIZE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchedFile {
    pub path: String,
    /// Lines added and removed, unknown for what is not text.
    pub lines: Option<(u32, u32)>,
}

#[derive(Clone, Debug)]
pub struct Patch {
    pub files: Vec<PatchedFile>,
    /// Subjects of the commits in it, when it has their authors and their messages.
    pub commits: Vec<String>,
    content: Vec<u8>,
}

/// Writes a commit with its author and its message.
pub fn save_commit(workdir: &Path, id: ObjectId, file: &Path) -> Result<()> {
    let id: String = id.to_string();
    let args: Vec<&str> =
        ["format-patch", "-1", "--stdout"].into_iter().chain(FORMAT).chain([id.as_str()]).collect();
    save(&command::read(workdir, &args)?, file)
}

/// Writes what is not committed in these files, the new ones included.
pub fn save_changes(workdir: &Path, paths: &[String], file: &Path) -> Result<()> {
    let args: Vec<&str> = ["diff", "--cached", "--find-renames"].into_iter().chain(FORMAT).collect();
    save(&command::read_changes(workdir, &args, paths)?, file)
}

fn save(content: &[u8], file: &Path) -> Result<()> {
    ensure!(!content.is_empty(), "There is nothing to write in this patch");
    std::fs::write(file, content).with_context(|| format!("Cannot write {}", file.display()))
}

/// Name that a patch gets from what it is about.
pub fn suggested_name(subject: &str) -> String {
    let words: String = subject.chars().map(|letter| if letter.is_alphanumeric() { letter } else { ' ' }).collect();
    let mut name: String = words.split_whitespace().collect::<Vec<&str>>().join("-").chars().take(60).collect();
    if name.is_empty() {
        name.push_str("changes");
    }
    format!("{}.patch", name.trim_end_matches('-'))
}

pub fn read(workdir: &Path, file: &Path) -> Result<Patch> {
    let size: u64 = std::fs::metadata(file).with_context(|| format!("Cannot read {}", file.display()))?.len();
    ensure!(size <= MAX_SIZE, "This patch is too large");
    let content: Vec<u8> = std::fs::read(file).with_context(|| format!("Cannot read {}", file.display()))?;
    let content: Vec<u8> = normalized(content);
    let list: String = with_file(&content, |file| command::run(workdir, &["apply", "--numstat", "-z", file]))
        .ok()
        .filter(|list| !list.is_empty())
        .context("This file is not a patch, or it is damaged")?;
    let files: Vec<PatchedFile> = list
        .split('\0')
        .filter_map(|record| {
            let mut fields = record.trim_start().splitn(3, '\t');
            let (added, removed, path): (&str, &str, &str) = (fields.next()?, fields.next()?, fields.next()?);
            let lines: Option<(u32, u32)> = added.parse().ok().zip(removed.parse().ok());
            Some(PatchedFile { path: path.to_owned(), lines })
        })
        .collect();
    let commits: Vec<String> = subjects(&content);
    Ok(Patch { files, commits, content })
}

/// Changes the files, or nothing at all when one of them does not fit.
pub fn apply(workdir: &Path, patch: &Patch) -> Result<()> {
    with_file(&patch.content, |file| command::run(workdir, &["apply", "--whitespace=nowarn", file])).map(drop)
}

/// Adds the commits of the patch to the current branch, or none of them when one does not fit.
pub fn commit(workdir: &Path, git_dir: &Path, patch: &Patch) -> Result<Outcome> {
    with_backup(workdir, git_dir, false, || {
        let before: String = command::run(workdir, &["rev-parse", "HEAD"])?;
        let added: Result<String> = with_file(&patch.content, |file| {
            command::run(workdir, &["am", "--3way", "--keep-cr", "--whitespace=nowarn", "--quiet", file])
        });
        if added.is_err() && git_dir.join("rebase-apply").exists() {
            command::run(workdir, &["am", "--abort"])?;
        }
        added?;
        // git skips without a word the commits that bring nothing
        let is_new: bool = command::run(workdir, &["rev-parse", "HEAD"])? != before;
        ensure!(is_new, "Your branch already has the commits of this patch");
        Ok(Outcome::Done)
    })
}

/// Windows PowerShell writes what it redirects in UTF-16, and some mailboxes change the ends of lines.
fn normalized(content: Vec<u8>) -> Vec<u8> {
    let content: Vec<u8> = match content.as_slice() {
        [0xFF, 0xFE, text @ ..] => {
            let units: Vec<u16> = text.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            String::from_utf16_lossy(&units).into_bytes()
        }
        [0xEF, 0xBB, 0xBF, text @ ..] => text.to_vec(),
        _ => content,
    };
    // when even its own lines end this way, it is not about the ones of the files
    let has_other_ends: bool = lines(&content)
        .find(|line| line.starts_with(b"diff --git ") || line.starts_with(b"--- "))
        .is_some_and(|line| line.ends_with(b"\r"));
    if !has_other_ends { return content; }
    let mut fixed: Vec<u8> = Vec::with_capacity(content.len());
    for line in content.split_inclusive(|byte| *byte == b'\n') {
        match line.strip_suffix(b"\r\n") {
            Some(line) => fixed.extend([line, b"\n"].concat()),
            None => fixed.extend(line),
        }
    }
    fixed
}

fn lines(content: &[u8]) -> impl Iterator<Item = &[u8]> {
    content.split(|byte| *byte == b'\n')
}

/// Subject of each commit, as `git format-patch` writes them.
fn subjects(content: &[u8]) -> Vec<String> {
    let mut subjects: Vec<String> = Vec::new();
    let mut is_header: bool = false;
    let mut is_subject: bool = false;
    for line in lines(content) {
        let is_start: bool = line.strip_prefix(b"From ").is_some_and(|rest| {
            rest.len() > 40 && rest[..40].iter().all(u8::is_ascii_hexdigit) && rest[40] == b' '
        });
        if is_start {
            (is_header, is_subject) = (true, false);
            continue;
        }
        if !is_header { continue; }
        let text: std::borrow::Cow<'_, str> = String::from_utf8_lossy(line);
        if let Some(subject) = text.strip_prefix("Subject: ") {
            let subject: &str = subject.strip_prefix("[PATCH").and_then(|rest| rest.split_once("] ")).map_or(subject, |(_, rest)| rest);
            subjects.push(subject.to_owned());
            is_subject = true;
        } else if is_subject && text.starts_with(' ') && let Some(last) = subjects.last_mut() {
            last.push_str(&text);
        } else {
            is_subject = false;
        }
        is_header = !line.is_empty();
    }
    subjects
}

fn with_file<T>(content: &[u8], job: impl FnOnce(&str) -> Result<T>) -> Result<T> {
    let mut file: tempfile::NamedTempFile = tempfile::NamedTempFile::new()?;
    file.write_all(content)?;
    file.flush()?;
    job(&file.path().to_string_lossy())
}
