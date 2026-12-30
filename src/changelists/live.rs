//! Link with the plugin of a running JetBrains IDE, through files of the Git directory.
//!
//! `state.json` is written by the plugin, `requests/` by this application. The plugin
//! deletes a request once the state shows it, and holds `lock` as long as it answers.

use super::{Changelist, Edit, write_atomically};
use crate::logs::Noted as _;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

const VERSION: u32 = 1;

/// Lines of a changed file that go into the next commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PickedLines {
    All,
    None,
    /// Every line except these ones, numbered from 1.
    Except {
        /// Fingerprint of the file the numbers are about.
        text: String,
        removed: Vec<u32>,
        added: Vec<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileLines {
    pub path: String,
    pub lines: PickedLines,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Request {
    pub edits: Vec<Edit>,
    pub lines: Vec<FileLines>,
}

/// What the plugin knows about a repository.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub ide: String,
    pub lines: Vec<FileLines>,
    /// Whether `lines` tells about every changed file, but for the untracked ones that are not
    /// checked. Otherwise it only has the files whose lines the IDE tracks.
    pub has_files: bool,
    /// Requests that this state may not show yet.
    pub waiting: Vec<String>,
}

#[derive(Deserialize)]
struct State {
    version: u32,
    ide: String,
    lists: Vec<Changelist>,
    lines: Vec<FileLines>,
    #[serde(default)]
    has_files: bool,
}

#[derive(Clone, Debug)]
pub struct Link {
    directory: PathBuf,
}

impl Link {
    pub fn in_storage(storage: &Path) -> Self {
        Self { directory: storage.join("ide") }
    }

    /// The plugin only looks at repositories that have this directory.
    pub fn prepare(&self) -> Result<()> {
        std::fs::create_dir_all(self.requests()).context("Cannot prepare the link with JetBrains IDEs")
    }

    fn requests(&self) -> PathBuf {
        self.directory.join("requests")
    }

    /// Whether a plugin answers. Its lock disappears with it, even after a crash.
    fn is_open(&self) -> bool {
        let Ok(file) = File::open(self.directory.join("lock")) else { return false };
        matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
    }

    /// Lists and lines of the IDE, with the edits it has not taken yet.
    pub(super) fn read(&self) -> Option<(Vec<Changelist>, Vec<Edit>, Live)> {
        if !self.is_open() { return None; }
        // before the state: a request that is gone by then is part of it
        let waiting: Vec<(String, Request)> = self.waiting();
        let json: Vec<u8> = std::fs::read(self.directory.join("state.json")).noted("Cannot read the state of the IDE").ok()?;
        let state: State = serde_json::from_slice(&json).noted("Cannot understand the state of the IDE").ok()?;
        if state.version != VERSION || state.lists.is_empty() { return None; }
        let (waiting, requests): (Vec<String>, Vec<Request>) = waiting.into_iter().unzip();
        let edits: Vec<Edit> = requests.into_iter().flat_map(|request| request.edits).collect();
        let live: Live = Live { ide: state.ide, lines: state.lines, has_files: state.has_files, waiting };
        Some((state.lists, edits, live))
    }

    fn waiting(&self) -> Vec<(String, Request)> {
        let mut requests: Vec<(String, Request)> = std::fs::read_dir(self.requests())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name: String = entry.file_name().into_string().ok()?;
                let request: Request = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
                name.ends_with(".json").then_some((name, request))
            })
            .collect();
        requests.sort_by(|(name, _), (other, _)| name.cmp(other));
        requests
    }

    /// Returns the name of the request.
    pub fn send(&self, request: &Request) -> Result<String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let now: Duration = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        // names are in the order of the requests
        let count: u32 = COUNT.fetch_add(1, Ordering::Relaxed);
        let name: String = format!("{:016}-{count:08}.json", now.as_millis());
        write_atomically(&self.requests().join(&name), &serde_json::to_vec(request)?)?;
        Ok(name)
    }

    /// Takes back the edits that an IDE left when it closed.
    pub(super) fn take_back(&self) -> Result<Vec<Edit>> {
        let requests: Vec<(String, Request)> = self.waiting();
        for (name, _) in &requests {
            std::fs::remove_file(self.requests().join(name))?;
        }
        Ok(requests.into_iter().flat_map(|(_, request)| request.edits).collect())
    }
}

/// Fingerprint of a text, the same whatever its line endings are (64-bit FNV-1a).
pub fn fingerprint(content: &[u8]) -> String {
    let content: &[u8] = content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut bytes = content.iter().peekable();
    while let Some(&byte) = bytes.next() {
        if byte == b'\r' && bytes.peek() == Some(&&b'\n') { continue; }
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_do_not_change_the_fingerprint() {
        assert_eq!(fingerprint(b""), "cbf29ce484222325");
        assert_eq!(fingerprint(b"a"), "af63dc4c8601ec8c");
        assert_eq!(fingerprint(b"\xef\xbb\xbfa\r\nb\r\n"), fingerprint(b"a\nb\n"));
        assert_ne!(fingerprint(b"a\rb"), fingerprint(b"ab"));
    }
}
