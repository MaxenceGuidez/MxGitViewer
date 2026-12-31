//! What a push is about to send, and where. Git answers rather than the history on screen, which can be filtered or late.

use super::command;
use super::refs::{RefKind, Refs};
use anyhow::Result;
use gix::ObjectId;
use rustc_hash::FxHashSet;
use std::path::Path;

/// Commits that are read. A new branch can have the whole history to send.
pub const MOST_COMMITS: usize = 1000;

/// Branch of a server that a local one can go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub remote: String,
    pub branch: String,
    /// The server does not have it yet, as of the last fetch.
    pub is_new: bool,
    /// The local branch pulls from it once it is pushed.
    pub becomes_upstream: bool,
}

impl Destination {
    /// Name of the branch once it is fetched, "origin/main".
    pub fn name(&self) -> String {
        format!("{}/{}", self.remote, self.branch)
    }
}

/// Every place that a branch can go to, the usual one first. Empty without any remote.
pub fn destinations(workdir: &Path, refs: &Refs, branch: &str) -> Vec<Destination> {
    let upstream: Option<(&str, &str)> = refs.upstreams.get(branch).and_then(|upstream| refs.split_remote(upstream));
    // a branch can also follow another one of this repository
    let upstream: Option<(&str, &str)> = upstream.filter(|(name, _)| refs.remotes.iter().any(|remote| remote.name == *name));
    let place = |remote: &str, name: &str| {
        let is_new: bool = refs.find(RefKind::Remote, &format!("{remote}/{name}")).is_none();
        let becomes_upstream: bool = upstream.is_none_or(|(followed, other)| is_new && followed == remote && other != name);
        Destination { remote: remote.to_owned(), branch: name.to_owned(), is_new, becomes_upstream }
    };
    let local: String = format!("refs/heads/{branch}");
    let usual: String = command::read(workdir, &["for-each-ref", "--format=%(push:remotename)", "--", &local])
        .map(|name| String::from_utf8_lossy(&name).trim().to_owned())
        .unwrap_or_default();
    let mut remotes: Vec<&str> = refs.remotes.iter().map(|remote| remote.name.as_str()).collect();
    remotes.sort_by_key(|name| *name != usual);
    // Git refuses to guess when both names differ: a branch made from origin/main must not go to it by itself
    let mut places: Vec<Destination> = remotes.into_iter().map(|remote| place(remote, branch)).collect();
    if let Some((remote, name)) = upstream.filter(|(_, name)| *name != branch) {
        places.insert(1.min(places.len()), place(remote, name));
    }
    places
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingCommit {
    pub id: ObjectId,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    /// Newest first, `MOST_COMMITS` of them at most.
    pub commits: Vec<OutgoingCommit>,
    pub count: usize,
    /// Commits of the server that the branch does not have: it refuses the push until they are pulled.
    pub behind: usize,
}

/// Commits that the server does not have, as of the last fetch.
pub fn outgoing(workdir: &Path, branch: &str, place: &Destination) -> Result<Outgoing> {
    let local: String = format!("refs/heads/{branch}");
    let known: String = match place.is_new {
        true => format!("--remotes={}", place.remote),
        false => format!("refs/remotes/{}", place.name()),
    };
    let limit: String = format!("--max-count={MOST_COMMITS}");
    let listed: Vec<u8> =
        command::read(workdir, &["log", "-z", "--format=%H%x1f%an%x1f%at%x1f%s", &limit, &local, "--not", &known, "--"])?;
    let commits: Vec<OutgoingCommit> =
        String::from_utf8_lossy(&listed).split('\0').filter(|line| !line.is_empty()).filter_map(parse_commit).collect();
    let count = |from: &str, known: &str| -> Result<usize> {
        let count: Vec<u8> = command::read(workdir, &["rev-list", "--count", from, "--not", known, "--"])?;
        Ok(String::from_utf8_lossy(&count).trim().parse()?)
    };
    Ok(Outgoing {
        count: if commits.len() < MOST_COMMITS { commits.len() } else { count(&local, &known)? },
        behind: if place.is_new { 0 } else { count(&known, &local)? },
        commits,
    })
}

fn parse_commit(line: &str) -> Option<OutgoingCommit> {
    let mut parts = line.splitn(4, '\x1f');
    Some(OutgoingCommit {
        id: ObjectId::from_hex(parts.next()?.as_bytes()).ok()?,
        author: parts.next()?.to_owned(),
        time: parts.next()?.parse().ok()?,
        subject: parts.next()?.to_owned(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalTag {
    pub name: String,
    /// First line of its message. A tag without any is only a name.
    pub title: Option<String>,
}

/// Tags of the commits of a branch, the latest version first.
pub fn tags_of(workdir: &Path, branch: &str) -> Result<Vec<LocalTag>> {
    let merged: String = format!("--merged=refs/heads/{branch}");
    let format: &str = "--format=%(refname:strip=2)%1f%(objecttype)%1f%(contents:subject)";
    let listed: Vec<u8> =
        command::read(workdir, &["for-each-ref", &merged, "--sort=-version:refname", format, "refs/tags"])?;
    let tag = |line: &str| {
        let mut parts = line.splitn(3, '\x1f');
        let (name, kind, title): (&str, &str, &str) = (parts.next()?, parts.next()?, parts.next()?);
        Some(LocalTag { name: name.to_owned(), title: (kind == "tag").then(|| title.to_owned()) })
    };
    Ok(String::from_utf8_lossy(&listed).lines().filter_map(tag).collect())
}

/// Asks the server for the names of its tags: nothing on this computer tells which ones were pushed.
pub fn tags_on(workdir: &Path, remote: &str) -> Result<FxHashSet<String>> {
    let listed: Vec<u8> = command::ask_quietly(workdir, &["ls-remote", "--tags", "--refs", "--", remote])?;
    let name = |line: &str| line.split_once("refs/tags/").map(|(_, name)| name.to_owned());
    Ok(String::from_utf8_lossy(&listed).lines().filter_map(name).collect())
}

/// Whether the user configured Git to send tags along with the commits.
pub fn follows_tags(workdir: &Path) -> bool {
    command::read(workdir, &["config", "--type=bool", "--get", "push.followTags"])
        .is_ok_and(|value| value.trim_ascii() == b"true")
}

/// Whether to refuse a commit whose submodules are nowhere else, unless the user told Git what to do with them.
fn checks_submodules(workdir: &Path) -> bool {
    workdir.join(".gitmodules").exists()
        && command::read(workdir, &["config", "--get-regexp", "^(push\\.recursesubmodules|submodule\\.recurse)$"]).is_err()
}

/// Sends the branch when there is a place for it, then the tags: they never leave without their commits.
pub fn send(workdir: &Path, remote: &str, branch: Option<(&str, &Destination)>, tags: &[String]) -> Result<()> {
    if let Some((branch, place)) = branch {
        let refspec: String = format!("refs/heads/{branch}:refs/heads/{}", place.branch);
        let mut args: Vec<&str> = vec!["push", "--no-follow-tags"];
        if place.becomes_upstream {
            args.push("--set-upstream");
        }
        if checks_submodules(workdir) {
            args.push("--recurse-submodules=check");
        }
        args.extend(["--", remote, &refspec]);
        command::run(workdir, &args)?;
    }
    if tags.is_empty() { return Ok(()); }
    let tags: Vec<String> = tags.iter().map(|name| format!("refs/tags/{name}")).collect();
    let mut args: Vec<&str> = vec!["push", "--no-follow-tags", "--", remote];
    args.extend(tags.iter().map(String::as_str));
    command::run(workdir, &args).map(drop)
}
