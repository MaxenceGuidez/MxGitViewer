use super::cache;
use super::graph::Graph;
use super::refs::{RefKind, Refs};
use crate::logs::Noted as _;
use anyhow::{Context as _, Result};
use gix::ObjectId;
use rustc_hash::FxHashMap;
use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const NO_COMMIT: u32 = u32::MAX;
const OCTOPUS: u32 = u32::MAX - 1;
const FIRST_PAGE: usize = 1_000;
const SMALLEST_PAGE: usize = 60;
const FIRST_DELAY: Duration = Duration::from_millis(30);
const TEXT_CHUNK: usize = 1 << 20;

pub type ExtraParents = FxHashMap<u32, Box<[u32]>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LoadState {
    Referenced,
    Loaded,
    Missing,
}

/// Fixed-size record: cloning the whole table is a plain memory copy.
#[derive(Clone, Copy, Debug)]
pub struct Commit {
    pub id: ObjectId,
    pub author_time: i64,
    pub commit_time: i64,
    pub author: u32,
    text_chunk: u32,
    text_start: u32,
    text_len: u32,
    parents: [u32; 2],
    state: LoadState,
}

impl Commit {
    fn referenced(id: ObjectId) -> Self {
        Self {
            id,
            author_time: 0,
            commit_time: 0,
            author: 0,
            text_chunk: 0,
            text_start: 0,
            text_len: 0,
            parents: [NO_COMMIT; 2],
            state: LoadState::Referenced,
        }
    }

    pub fn parents<'a>(&'a self, extra: &'a ExtraParents) -> &'a [u32] {
        if self.parents[1] == OCTOPUS {
            return extra.get(&self.parents[0]).map_or(&[], |parents| parents);
        }
        let count: usize = self.parents.iter().take_while(|&&parent| parent != NO_COMMIT).count();
        &self.parents[..count]
    }

    pub fn is_merge(&self) -> bool {
        self.parents[1] != NO_COMMIT
    }

    fn set_parents(&mut self, own_index: u32, parents: &[u32], extra: &mut ExtraParents) {
        self.parents = match *parents {
            [] => [NO_COMMIT; 2],
            [first] => [first, NO_COMMIT],
            [first, second] => [first, second],
            _ => {
                extra.insert(own_index, parents.into());
                [own_index, OCTOPUS]
            }
        };
    }

    #[cfg(test)]
    pub fn for_test(index: u32, parents: &[u32], extra: &mut ExtraParents) -> Self {
        let mut commit: Self = Self::referenced(ObjectId::null(gix::hash::Kind::Sha1));
        commit.set_parents(index, parents, extra);
        commit
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Author {
    pub name: String,
    pub email: String,
}

/// Immutable view of the history, cheap to share with the UI thread.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub commits: Arc<Vec<Commit>>,
    pub extra_parents: Arc<ExtraParents>,
    pub authors: Arc<Vec<Author>>,
    pub order: Arc<Vec<u32>>,
    pub graph: Arc<Graph>,
    pub refs: Arc<Refs>,
    /// Refs decorating a commit, as indexes into `refs.all`.
    pub decorations: Arc<FxHashMap<u32, Vec<u32>>>,
    texts: Vec<Arc<str>>,
    in_head: Arc<Vec<u64>>,
    pub complete: bool,
}

impl Snapshot {
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn commit_at(&self, row: usize) -> &Commit {
        &self.commits[self.order[row] as usize]
    }

    pub fn subject(&self, commit: &Commit) -> &str {
        let start: usize = commit.text_start as usize;
        self.texts
            .get(commit.text_chunk as usize)
            .map_or("", |text| &text[start..start + commit.text_len as usize])
    }

    pub fn author(&self, commit: &Commit) -> &Author {
        &self.authors[commit.author as usize]
    }

    /// Whether the commit is reachable from HEAD.
    pub fn in_head(&self, commit_index: u32) -> bool {
        self.in_head
            .get(commit_index as usize / 64)
            .is_some_and(|word| word & (1 << (commit_index % 64)) != 0)
    }

    /// Whether a commit is reachable from another one, itself included.
    pub fn holds(&self, tip: &ObjectId, id: &ObjectId) -> bool {
        let (Some(start), Some(end)) = (self.row_of(tip), self.row_of(id)) else { return false };
        if start > end { return false; }
        // a commit always comes before its parents
        let mut reached: rustc_hash::FxHashSet<u32> = std::iter::once(self.order[start]).collect();
        for index in &self.order[start..end] {
            if !reached.remove(index) { continue; }
            reached.extend(self.commits[*index as usize].parents(&self.extra_parents));
        }
        reached.contains(&self.order[end])
    }

    /// Whether a commit is reachable from any of the others.
    pub fn is_in_any(&self, tips: &rustc_hash::FxHashSet<ObjectId>, id: &ObjectId) -> bool {
        let mut reached: rustc_hash::FxHashSet<u32> = rustc_hash::FxHashSet::default();
        for &index in self.order.iter() {
            let commit: &Commit = &self.commits[index as usize];
            let is_reached: bool = reached.remove(&index) || tips.contains(&commit.id);
            if commit.id == *id { return is_reached; }
            if is_reached {
                reached.extend(commit.parents(&self.extra_parents));
            }
        }
        false
    }

    /// Commits from one down to another, both included, newest first. None when a merge is on the way.
    pub fn line(&self, tip: &ObjectId, id: &ObjectId) -> Option<Vec<u32>> {
        let mut line: Vec<u32> = vec![self.order[self.row_of(tip)?]];
        loop {
            let commit: &Commit = &self.commits[*line.last()? as usize];
            if commit.state == LoadState::Referenced || commit.is_merge() { return None; }
            if commit.id == *id { return Some(line); }
            line.push(*commit.parents(&self.extra_parents).first()?);
        }
    }

    /// Subjects of the last commits of the current branch, each one once, without the merges.
    pub fn last_subjects(&self, count: usize) -> Vec<(ObjectId, String)> {
        let mut subjects: Vec<(ObjectId, String)> = Vec::new();
        let mut next: Option<u32> = self.refs.head_target().and_then(|id| self.row_of(&id)).map(|row| self.order[row]);
        while let Some(index) = next.filter(|_| subjects.len() < count) {
            let commit: &Commit = &self.commits[index as usize];
            if commit.state == LoadState::Referenced { break; }
            let subject: &str = self.subject(commit);
            if !commit.is_merge() && !subjects.iter().any(|(_, known)| known == subject) {
                subjects.push((commit.id, subject.to_owned()));
            }
            next = commit.parents(&self.extra_parents).first().copied();
        }
        subjects
    }

    /// Commits that are reachable from `tip` and not from `kept`, newest first.
    pub fn missing_from(&self, kept: &ObjectId, tip: &ObjectId) -> Vec<u32> {
        let mut missing: Vec<u32> = Vec::new();
        let Some(row) = self.row_of(tip) else { return missing };
        let start: usize = self.row_of(kept).map_or(row, |kept| kept.min(row));
        let mut reached: rustc_hash::FxHashSet<u32> = rustc_hash::FxHashSet::from_iter([self.order[row]]);
        let mut safe: rustc_hash::FxHashSet<u32> = rustc_hash::FxHashSet::default();
        for &index in &self.order[start..] {
            if reached.is_empty() { break; }
            let commit: &Commit = &self.commits[index as usize];
            let is_safe: bool = safe.remove(&index) || commit.id == *kept;
            let is_reached: bool = reached.remove(&index);
            if is_safe {
                safe.extend(commit.parents(&self.extra_parents));
            } else if is_reached {
                missing.push(index);
                reached.extend(commit.parents(&self.extra_parents));
            }
        }
        missing
    }

    pub fn row_of(&self, id: &ObjectId) -> Option<usize> {
        self.order.iter().position(|&index| self.commits[index as usize].id == *id)
    }

    pub fn row_of_prefix(&self, prefix: &str) -> Option<usize> {
        let prefix: gix::hash::Prefix = gix::hash::Prefix::from_hex(prefix).ok()?;
        self.order
            .iter()
            .position(|&index| prefix.cmp_oid(&self.commits[index as usize].id).is_eq())
    }
}

/// Which history to show: everything, or what the given refs reach.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    pub branches: Vec<String>,
}

/// Tells whether the configuration changed: when it was written, and its length.
type ConfigStamp = (std::time::SystemTime, u64);

const OBJECT_CACHE: usize = 16 * 1024 * 1024;

/// Owns every commit decoded so far, so a refresh only reads new ones.
pub struct LogLoader {
    repo: gix::Repository,
    /// Its configuration when it was opened.
    config: Option<ConfigStamp>,
    commits: Vec<Commit>,
    extra_parents: ExtraParents,
    index: FxHashMap<ObjectId, u32>,
    authors: Vec<Author>,
    author_index: FxHashMap<Box<[u8]>, u32>,
    texts: Vec<Arc<str>>,
    open_text: String,
    buffer: Vec<u8>,
    cached_commits: usize,
}

impl LogLoader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut repo: gix::Repository =
            gix::open(path).with_context(|| format!("Cannot open {}", path.display()))?;
        repo.object_cache_size_if_unset(OBJECT_CACHE);
        let mut loader: Self = Self {
            config: config_stamp(&repo),
            repo,
            commits: Vec::new(),
            extra_parents: ExtraParents::default(),
            index: FxHashMap::default(),
            authors: Vec::new(),
            author_index: FxHashMap::default(),
            texts: Vec::new(),
            open_text: String::with_capacity(64 * 1024),
            buffer: Vec::new(),
            cached_commits: 0,
        };
        loader.load_cache();
        Ok(loader)
    }

    /// Loads the history. `publish` gets growing partial logs, then the full one.
    pub fn load(&mut self, scope: &Scope, mut publish: impl FnMut(Snapshot)) -> Result<()> {
        let started: Instant = Instant::now();
        let mut next_delay: Duration = FIRST_DELAY;
        let mut is_first: bool = true;
        self.follow_config()?;
        let refs: Arc<Refs> = Arc::new(Refs::read(&self.repo)?);
        let tips: Vec<ObjectId> = refs.tips(&scope.branches);

        let mut heap: BinaryHeap<(i64, std::cmp::Reverse<u32>)> = BinaryHeap::new();
        let mut seen: Vec<bool> = vec![false; self.commits.len()];
        for tip in tips {
            let index: u32 = self.reference(tip);
            self.discover(index, &mut seen, &mut heap);
        }

        let mut order: Vec<u32> = Vec::with_capacity(self.commits.len());
        let mut popped: Vec<bool> = Vec::new();
        let mut is_topological: bool = true;
        let mut parents: Vec<u32> = Vec::new();
        while let Some((_, std::cmp::Reverse(index))) = heap.pop() {
            order.push(index);
            if popped.len() < self.commits.len() {
                popped.resize(self.commits.len(), false);
            }
            popped[index as usize] = true;
            parents.clear();
            parents.extend_from_slice(self.commits[index as usize].parents(&self.extra_parents));
            for &parent in &parents {
                is_topological &= !popped.get(parent as usize).copied().unwrap_or(false);
                self.discover(parent, &mut seen, &mut heap);
            }
            let is_page: bool = is_first && order.len() == FIRST_PAGE;
            let is_due: bool = order.len() >= SMALLEST_PAGE && order.len() % 16 == 0 && started.elapsed() >= next_delay;
            if (is_page || is_due) && !heap.is_empty() {
                publish(self.snapshot(order.clone(), &refs, false));
                is_first = false;
                // each partial log costs a copy, so space them out
                next_delay = started.elapsed() * 4;
            }
        }
        if !is_topological {
            order = self.sort_topologically(&order);
        }
        publish(self.snapshot(order, &refs, true));
        if self.commits.len() > self.cached_commits {
            // a missing cache only costs time, so its failure is not an error
            let _ = self.save_cache().noted("Cannot save the cache of the history");
        }
        Ok(())
    }

    /// The remotes and what branches follow are there, but only read when a repository is opened.
    fn follow_config(&mut self) -> Result<()> {
        let config: Option<ConfigStamp> = config_stamp(&self.repo);
        if self.config == config { return Ok(()); }
        self.repo.reload()?;
        self.repo.object_cache_size_if_unset(OBJECT_CACHE);
        self.config = config;
        Ok(())
    }

    fn cache_file(&self) -> PathBuf {
        super::storage_in(self.repo.common_dir()).join("log.cache")
    }

    fn save_cache(&mut self) -> Result<()> {
        self.seal_text();
        let mut writer: cache::Writer = cache::Writer::new();
        writer.number(self.authors.len() as u32);
        for author in &self.authors {
            writer.text(&author.name);
            writer.text(&author.email);
        }
        writer.number(self.texts.len() as u32);
        for text in &self.texts {
            writer.text(text);
        }
        writer.number(self.commits.len() as u32);
        for commit in &self.commits {
            let is_loaded: bool = commit.state == LoadState::Loaded;
            writer.bytes(commit.id.as_slice());
            writer.number(u32::from(is_loaded));
            if !is_loaded { continue; }
            writer.long(commit.author_time);
            writer.long(commit.commit_time);
            for number in [commit.author, commit.text_chunk, commit.text_start, commit.text_len] {
                writer.number(number);
            }
            let parents: &[u32] = commit.parents(&self.extra_parents);
            writer.number(parents.len() as u32);
            parents.iter().for_each(|&parent| writer.number(parent));
        }
        crate::changelists::write_atomically(&self.cache_file(), &writer.finish())?;
        self.cached_commits = self.commits.len();
        Ok(())
    }

    /// Restores commits decoded by a previous run; ignores a damaged file.
    fn load_cache(&mut self) -> Option<()> {
        let content: Vec<u8> = std::fs::read(self.cache_file()).ok()?;
        let mut reader: cache::Reader<'_> = cache::Reader::open(&content)?;
        let mut authors: Vec<Author> = Vec::new();
        for _ in 0..reader.number()? {
            authors.push(Author { name: reader.text()?.to_owned(), email: reader.text()?.to_owned() });
        }
        let mut texts: Vec<Arc<str>> = Vec::new();
        for _ in 0..reader.number()? {
            texts.push(Arc::from(reader.text()?));
        }
        let count: u32 = reader.number()?;
        let mut commits: Vec<Commit> = Vec::with_capacity((count as usize).min(content.len() / 24));
        let mut extra_parents: ExtraParents = ExtraParents::default();
        let mut parents: Vec<u32> = Vec::new();
        for index in 0..count {
            let mut commit: Commit = Commit::referenced(ObjectId::from_bytes_or_panic(reader.bytes(20)?));
            if reader.number()? == 1 {
                commit.author_time = reader.long()?;
                commit.commit_time = reader.long()?;
                commit.author = reader.number()?;
                commit.text_chunk = reader.number()?;
                commit.text_start = reader.number()?;
                commit.text_len = reader.number()?;
                parents.clear();
                for _ in 0..reader.number()? {
                    parents.push(reader.number().filter(|&parent| parent < count)?);
                }
                commit.set_parents(index, &parents, &mut extra_parents);
                commit.state = LoadState::Loaded;
                let end: usize = commit.text_start as usize + commit.text_len as usize;
                texts.get(commit.text_chunk as usize)?.get(commit.text_start as usize..end)?;
                authors.get(commit.author as usize)?;
            }
            commits.push(commit);
        }
        self.index = commits.iter().enumerate().map(|(index, commit)| (commit.id, index as u32)).collect();
        self.author_index = authors
            .iter()
            .enumerate()
            .map(|(index, author)| (format!("{} <{}>", author.name, author.email).into_bytes().into(), index as u32))
            .collect();
        self.cached_commits = commits.len();
        self.commits = commits;
        self.authors = authors;
        self.texts = texts;
        self.extra_parents = extra_parents;
        Some(())
    }

    fn reference(&mut self, id: ObjectId) -> u32 {
        *self.index.entry(id).or_insert_with(|| {
            self.commits.push(Commit::referenced(id));
            (self.commits.len() - 1) as u32
        })
    }

    fn discover(&mut self, index: u32, seen: &mut Vec<bool>, heap: &mut BinaryHeap<(i64, std::cmp::Reverse<u32>)>) {
        if seen.len() < self.commits.len() {
            seen.resize(self.commits.len(), false);
        }
        if std::mem::replace(&mut seen[index as usize], true) { return; }
        if self.commits[index as usize].state != LoadState::Loaded {
            self.decode(index);
        }
        let commit: &Commit = &self.commits[index as usize];
        if commit.state == LoadState::Loaded {
            heap.push((commit.commit_time, std::cmp::Reverse(index)));
        }
    }

    fn decode(&mut self, index: u32) {
        let id: ObjectId = self.commits[index as usize].id;
        let mut buffer: Vec<u8> = std::mem::take(&mut self.buffer);
        let is_commit: bool = gix::prelude::Find::try_find(&self.repo.objects, &id, &mut buffer)
            .ok()
            .flatten()
            .is_some_and(|object| object.kind == gix::object::Kind::Commit);
        if is_commit {
            self.parse(index, &buffer);
        } else {
            // shallow boundary or a tag on a non-commit
            self.commits[index as usize].state = LoadState::Missing;
        }
        self.buffer = buffer;
    }

    fn parse(&mut self, index: u32, data: &[u8]) {
        let mut parents: smallvec::SmallVec<u32, 4> = smallvec::SmallVec::new();
        let mut author_line: &[u8] = &[];
        let mut committer_line: &[u8] = &[];
        let mut rest: &[u8] = data;
        while let Some(end) = memchr::memchr(b'\n', rest) {
            let line: &[u8] = &rest[..end];
            rest = &rest[end + 1..];
            if line.is_empty() { break; }
            if let Some(hex) = line.strip_prefix(b"parent ") {
                if let Ok(id) = ObjectId::from_hex(hex) {
                    parents.push(self.reference(id));
                }
            } else if let Some(author) = line.strip_prefix(b"author ") {
                author_line = author;
            } else if let Some(committer) = line.strip_prefix(b"committer ") {
                committer_line = committer;
            }
        }
        let message: &[u8] = rest.trim_ascii_start();
        let subject_end: usize = memchr::memchr(b'\n', message).unwrap_or(message.len());
        let subject: std::borrow::Cow<'_, str> = String::from_utf8_lossy(message[..subject_end].trim_ascii_end());

        let (identity, author_time) = split_signature(author_line);
        let (_, commit_time) = split_signature(committer_line);
        let author: u32 = self.intern_author(identity);
        let (text_chunk, text_start) = self.push_text(&subject);
        let commit: &mut Commit = &mut self.commits[index as usize];
        commit.author_time = author_time;
        commit.commit_time = commit_time;
        commit.author = author;
        commit.text_chunk = text_chunk;
        commit.text_start = text_start;
        commit.text_len = subject.len() as u32;
        commit.state = LoadState::Loaded;
        commit.set_parents(index, &parents, &mut self.extra_parents);
    }

    fn intern_author(&mut self, identity: &[u8]) -> u32 {
        if let Some(&author) = self.author_index.get(identity) { return author; }
        let text: std::borrow::Cow<'_, str> = String::from_utf8_lossy(identity);
        let (name, email) = text.rsplit_once('<').unwrap_or((&text, ""));
        self.authors.push(Author {
            name: name.trim().to_owned(),
            email: email.trim_end_matches('>').trim().to_owned(),
        });
        let author: u32 = (self.authors.len() - 1) as u32;
        self.author_index.insert(identity.into(), author);
        author
    }

    fn push_text(&mut self, text: &str) -> (u32, u32) {
        if self.open_text.len() + text.len() > TEXT_CHUNK {
            self.seal_text();
        }
        let start: u32 = self.open_text.len() as u32;
        self.open_text.push_str(text);
        (self.texts.len() as u32, start)
    }

    fn seal_text(&mut self) {
        if self.open_text.is_empty() { return; }
        self.texts.push(Arc::from(self.open_text.as_str()));
        self.open_text.clear();
    }

    /// Clock skew can put a parent above its child; restore a valid order.
    fn sort_topologically(&self, order: &[u32]) -> Vec<u32> {
        let mut children: Vec<u32> = vec![0; self.commits.len()];
        for &index in order {
            for &parent in self.commits[index as usize].parents(&self.extra_parents) {
                children[parent as usize] += 1;
            }
        }
        let entry = |index: u32| (self.commits[index as usize].commit_time, std::cmp::Reverse(index));
        let mut heap: BinaryHeap<(i64, std::cmp::Reverse<u32>)> =
            order.iter().filter(|&&index| children[index as usize] == 0).map(|&index| entry(index)).collect();
        let mut sorted: Vec<u32> = Vec::with_capacity(order.len());
        while let Some((_, std::cmp::Reverse(index))) = heap.pop() {
            sorted.push(index);
            for &parent in self.commits[index as usize].parents(&self.extra_parents) {
                children[parent as usize] -= 1;
                if children[parent as usize] == 0 && self.commits[parent as usize].state == LoadState::Loaded {
                    heap.push(entry(parent));
                }
            }
        }
        sorted
    }

    fn snapshot(&mut self, order: Vec<u32>, refs: &Arc<Refs>, complete: bool) -> Snapshot {
        self.seal_text();
        let mut decorations: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (position, reference) in refs.all.iter().enumerate() {
            if let Some(&index) = self.index.get(&reference.target) {
                decorations.entry(index).or_default().push(position as u32);
            }
        }
        let head: Option<u32> = refs.head_target().and_then(|id| self.index.get(&id).copied());
        let mut in_head: Vec<u64> = vec![0; self.commits.len().div_ceil(64)];
        if let Some(head) = head {
            in_head[head as usize / 64] |= 1 << (head % 64);
        }
        for &index in &order {
            if in_head[index as usize / 64] & (1 << (index % 64)) == 0 { continue; }
            for &parent in self.commits[index as usize].parents(&self.extra_parents) {
                in_head[parent as usize / 64] |= 1 << (parent % 64);
            }
        }
        let main: Option<u32> = refs
            .main_branch()
            .and_then(|reference| self.index.get(&reference.target).copied())
            .filter(|index| order.contains(index))
            .or(head);
        let graph: Graph = Graph::build(&order, &self.commits, &self.extra_parents, main);
        Snapshot {
            commits: Arc::new(self.commits.clone()),
            extra_parents: Arc::new(self.extra_parents.clone()),
            authors: Arc::new(self.authors.clone()),
            order: Arc::new(order),
            graph: Arc::new(graph),
            refs: refs.clone(),
            decorations: Arc::new(decorations),
            texts: self.texts.clone(),
            in_head: Arc::new(in_head),
            complete,
        }
    }
}

/// Splits `Name <mail> 1700000000 +0100` into identity and seconds.
fn split_signature(line: &[u8]) -> (&[u8], i64) {
    let Some(end) = memchr::memrchr(b'>', line) else { return (line, 0) };
    let seconds: i64 = std::str::from_utf8(&line[end + 1..])
        .ok()
        .and_then(|time| time.split_ascii_whitespace().next())
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(0);
    (&line[..=end], seconds)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub text: String,
    pub regex: bool,
    pub match_case: bool,
    pub author: Option<String>,
    /// Oldest author time to keep, in Unix seconds.
    pub since: Option<i64>,
    /// Files and directories to keep the commits of, all of them when empty.
    pub paths: Vec<String>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.author.is_none() && self.since.is_none() && self.paths.is_empty()
    }

    /// Rows matching the filter. `path_commits` is the result of a path lookup.
    pub fn apply(&self, snapshot: &Snapshot, path_commits: Option<&rustc_hash::FxHashSet<ObjectId>>) -> Result<Vec<u32>> {
        let pattern: Option<regex::Regex> = if self.text.is_empty() {
            None
        } else {
            let source: String = if self.regex { self.text.clone() } else { regex::escape(&self.text) };
            Some(regex::RegexBuilder::new(&source).case_insensitive(!self.match_case).build()?)
        };
        let is_hash: bool = self.text.len() >= 4 && self.text.bytes().all(|byte| byte.is_ascii_hexdigit());
        let hash_prefix: Option<gix::hash::Prefix> =
            if is_hash { gix::hash::Prefix::from_hex(&self.text).ok() } else { None };
        let authors: Option<Vec<bool>> = self
            .author
            .as_ref()
            .map(|name| snapshot.authors.iter().map(|author| author.name == *name).collect());

        let matches = |row: &u32| -> bool {
            let commit: &Commit = &snapshot.commits[snapshot.order[*row as usize] as usize];
            if self.since.is_some_and(|since| commit.author_time < since) { return false; }
            if authors.as_ref().is_some_and(|authors| !authors[commit.author as usize]) { return false; }
            if path_commits.is_some_and(|commits| !commits.contains(&commit.id)) { return false; }
            let Some(pattern) = &pattern else { return true };
            pattern.is_match(snapshot.subject(commit))
                || hash_prefix.as_ref().is_some_and(|prefix| prefix.cmp_oid(&commit.id).is_eq())
        };
        Ok((0..snapshot.len() as u32).filter(matches).collect())
    }
}

fn config_stamp(repo: &gix::Repository) -> Option<ConfigStamp> {
    let config: std::fs::Metadata = std::fs::metadata(repo.common_dir().join("config")).ok()?;
    Some((config.modified().ok()?, config.len()))
}

impl Refs {
    fn tips(&self, branches: &[String]) -> Vec<ObjectId> {
        let mut tips: Vec<ObjectId> = if branches.is_empty() {
            self.all.iter().filter(|reference| reference.kind != RefKind::Stash).map(|reference| reference.target).collect()
        } else {
            self.all
                .iter()
                .filter(|reference| branches.contains(&reference.name))
                .map(|reference| reference.target)
                .collect()
        };
        if branches.is_empty() || branches.iter().any(|branch| branch == "HEAD") {
            tips.extend(self.head_target());
        }
        tips
    }
}
