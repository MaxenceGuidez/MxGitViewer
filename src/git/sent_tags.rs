//! Tags of this computer that the servers have too. Git does not remember it, unlike for the branches, so their answers
//! are kept until the next ones.

use super::remotes::{self, Remote};
use super::{push, storage_in};
use anyhow::{Context as _, Result};
use gix::bstr::ByteSlice as _;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long an answer is good for when no tag came or went here.
const TRUST: Duration = Duration::from_secs(5 * 60);

/// Names of the tags that each remote has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SentTags(FxHashMap<String, FxHashSet<String>>);

/// When the servers were last asked, and about what.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    at: Instant,
    about: u64,
}

impl SentTags {
    pub fn read(git_dir: &Path) -> Self {
        let text: Option<Vec<u8>> = std::fs::read(file(git_dir)).ok();
        Self(text.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default())
    }

    pub fn write(&self, git_dir: &Path) -> Result<()> {
        let file: PathBuf = file(git_dir);
        std::fs::create_dir_all(storage_in(git_dir))?;
        std::fs::write(&file, serde_json::to_vec(&self.0)?).with_context(|| format!("Cannot write {}", file.display()))
    }

    /// Whether any remote has it.
    pub fn contains(&self, tag: &str) -> bool {
        self.0.values().any(|tags| tags.contains(tag))
    }

    pub fn add(&mut self, remote: &str, tags: &[String]) {
        self.0.entry(remote.to_owned()).or_default().extend(tags.iter().cloned());
    }

    /// Asks the remotes again, unless `last` is still good. A remote that does not answer keeps what is known about it.
    ///
    /// `None` when there is nothing new to know.
    pub fn ask(&self, workdir: &Path, last: Option<Asked>) -> Result<Option<(Self, Asked)>> {
        let repository: gix::Repository = gix::open(workdir)?;
        let local: FxHashSet<String> = names(&repository)?;
        let remotes: Vec<String> = remotes::read(repository.config_snapshot().plumbing())
            .into_iter()
            .map(|Remote { name, .. }| name)
            .collect();
        let about: u64 = fingerprint(&local, &remotes);
        if last.is_some_and(|last| last.about == about && last.at.elapsed() < TRUST) { return Ok(None); }
        let mut sent: Self = Self::default();
        let mut has_answer: bool = local.is_empty() || remotes.is_empty();
        for remote in remotes.into_iter().filter(|_| !local.is_empty()) {
            let mut tags: FxHashSet<String> = match push::tags_on(workdir, &remote) {
                Ok(tags) => {
                    has_answer = true;
                    tags
                }
                Err(_) => self.0.get(&remote).cloned().unwrap_or_default(),
            };
            // servers can have thousands that nobody fetched
            tags.retain(|tag| local.contains(tag));
            sent.0.insert(remote, tags);
        }
        Ok(has_answer.then(|| (sent, Asked { at: Instant::now(), about })))
    }
}

fn file(git_dir: &Path) -> PathBuf {
    storage_in(git_dir).join("sent-tags.json")
}

fn names(repository: &gix::Repository) -> Result<FxHashSet<String>> {
    let references = repository.references()?;
    Ok(references.tags()?.flatten().map(|tag| tag.name().shorten().to_str_lossy().into_owned()).collect())
}

fn fingerprint(tags: &FxHashSet<String>, remotes: &[String]) -> u64 {
    let of_tag = |tag: &String| {
        let mut hasher: FxHasher = FxHasher::default();
        tag.hash(&mut hasher);
        hasher.finish()
    };
    // a set has no order
    let mut hasher: FxHasher = FxHasher::default();
    tags.iter().map(of_tag).fold(0, u64::wrapping_add).hash(&mut hasher);
    remotes.hash(&mut hasher);
    hasher.finish()
}
