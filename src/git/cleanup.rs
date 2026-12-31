//! Local branches that have nothing left to give, and commits that no branch has anymore.

use super::command;
use super::refs::{RefKind, Refs};
use anyhow::{Context as _, Result, ensure};
use gix::ObjectId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::path::Path;

/// Moves of HEAD that are read.
const MAX_MOVES: &str = "--max-count=5000";
/// Ends of lost commits that are told about, the latest first.
const MAX_LOST: usize = 100;

/// Branch whose changes are all in the main one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub name: String,
    pub id: ObjectId,
    pub subject: String,
    pub time: i64,
    /// Its commits are not there, but what they do is: they came as a single one, or as copies.
    pub is_squashed: bool,
    /// It is at the same place as the main one: it may have just been made.
    pub is_new: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    /// Branch that the other ones are compared with.
    pub main: String,
    pub merged: Vec<Merged>,
}

/// Commits that no branch, tag nor stash has, or a branch that was deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    /// Last commit.
    pub id: ObjectId,
    pub subject: String,
    pub author: String,
    pub time: i64,
    /// Branch that ended there, when it does not exist anymore.
    pub branch: Option<String>,
    /// Commits that nothing else has. None at all when the branch was merged before.
    pub count: usize,
}

fn text(output: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(output)
}

/// Lists the branches that can be deleted without losing anything. The one in use, in any folder, never is.
pub fn read_merged(workdir: &Path, refs: &Refs) -> Result<Cleanup> {
    let main = refs.main_branch().map(|branch| (branch.name.clone(), branch.target));
    let current = || Some((refs.current_branch()?.to_owned(), refs.head_target()?));
    let (main, target): (String, ObjectId) = main.or_else(current).context("There is no branch to compare the other ones with")?;
    // the one of the server can be ahead of the one here
    let upstream: Option<ObjectId> =
        refs.upstreams.get(&main).and_then(|upstream| refs.find(RefKind::Remote, upstream)).map(|branch| branch.target);
    let targets: Vec<ObjectId> = [target].into_iter().chain(upstream.filter(|upstream| *upstream != target)).collect();

    let format: &str = "--format=%(refname:lstrip=2)%00%(objectname)%00%(worktreepath)%00%(committerdate:unix)%00%(subject)";
    let read = |filter: &str| command::read(workdir, &["for-each-ref", "--sort=-committerdate", format, filter, "refs/heads"]);
    // the main one can be on the server only
    let names: FxHashSet<&str> = [main.as_str()].into_iter().chain(refs.split_remote(&main).map(|(_, name)| name)).collect();
    let branches = |output: &[u8], is_squashed: bool| -> Vec<Merged> {
        let branch = |line: &str| -> Option<Merged> {
            let mut fields = line.splitn(5, '\0');
            let (name, id, folder): (&str, &str, &str) = (fields.next()?, fields.next()?, fields.next()?);
            let (time, subject): (&str, &str) = (fields.next()?, fields.next()?);
            if !folder.is_empty() || names.contains(name) { return None; }
            let id: ObjectId = ObjectId::from_hex(id.as_bytes()).ok()?;
            let time: i64 = time.parse().unwrap_or_default();
            Some(Merged { name: name.to_owned(), id, subject: subject.to_owned(), time, is_squashed, is_new: targets.contains(&id) })
        };
        text(output).lines().filter_map(branch).collect()
    };
    let mut merged: Vec<Merged> = Vec::new();
    for target in &targets {
        merged.extend(branches(&read(&format!("--merged={target}"))?, false));
    }
    for base in targets.iter().map(ObjectId::to_string) {
        let tree: Vec<u8> = command::read(workdir, &["rev-parse", "--verify", &format!("{base}^{{tree}}")])?;
        let brings_nothing = |branch: &Merged| -> bool {
            let args: [&str; 5] = ["merge-tree", "--write-tree", "--no-messages", &base, &branch.id.to_string()];
            // it fails on conflicts, and when both have nothing in common
            command::read(workdir, &args).is_ok_and(|merged| merged.trim_ascii() == tree.trim_ascii())
        };
        let known: FxHashSet<String> = merged.iter().map(|branch| branch.name.clone()).collect();
        let others: Vec<Merged> = branches(&read(&format!("--no-merged={base}"))?, true);
        merged.extend(others.into_iter().filter(|branch| !known.contains(&branch.name) && brings_nothing(branch)));
    }
    let mut seen: FxHashSet<String> = FxHashSet::default();
    merged.retain(|branch| seen.insert(branch.name.clone()));
    merged.sort_by_key(|branch| std::cmp::Reverse(branch.time));
    Ok(Cleanup { main, merged })
}

/// Deletes these branches, unless one moved since it was listed.
pub fn delete(workdir: &Path, branches: &[Merged]) -> Result<()> {
    for branch in branches {
        let reference: String = format!("refs/heads/{}", branch.name);
        let id: String = command::run(workdir, &["rev-parse", "--verify", "--quiet", &reference])?;
        ensure!(branch.id == ObjectId::from_hex(id.as_bytes())?, "A branch moved meanwhile, nothing was done. Try again.");
    }
    let args: Vec<&str> =
        ["branch", "-D", "--"].into_iter().chain(branches.iter().map(|branch| branch.name.as_str())).collect();
    command::run(workdir, &args).map(drop)
}

/// Finds what was left behind in the moves of HEAD, that Git keeps for a while. Every commit that was made here is there.
pub fn read_lost(workdir: &Path, refs: &Refs) -> Result<Vec<Lost>> {
    let args: [&str; 6] = ["log", "-g", "--no-show-signature", MAX_MOVES, "--format=%H%x00%gs", "HEAD"];
    let output: Vec<u8> = command::read(workdir, &args)?;
    let output: Cow<'_, str> = text(&output);
    let moves: Vec<(ObjectId, &str)> = output
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .filter_map(|(id, reason)| Some((ObjectId::from_hex(id.as_bytes()).ok()?, reason)))
        .collect();
    let deleted: Vec<(String, ObjectId)> = deleted_branches(&moves, refs);

    let unreachable = |starts: &str| -> Result<Vec<(ObjectId, Vec<ObjectId>)>> {
        let args: [&str; 5] = ["rev-list", "--ignore-missing", "--parents", "--stdin", "--topo-order"];
        let ids = |line: &str| -> Option<(ObjectId, Vec<ObjectId>)> {
            let mut ids = line.split(' ').filter_map(|id| ObjectId::from_hex(id.as_bytes()).ok());
            Some((ids.next()?, ids.collect()))
        };
        Ok(text(&command::read_with(workdir, &args, starts)?).lines().filter_map(ids).collect())
    };
    let visited: FxHashSet<ObjectId> = moves.iter().map(|(id, _)| *id).collect();
    let starts: String = visited.iter().map(|id| format!("{id}\n")).collect();
    let commits: Vec<(ObjectId, Vec<ObjectId>)> = unreachable(&format!("{starts}--not\n--all\nHEAD\n"))?;
    let parents: FxHashMap<ObjectId, &[ObjectId]> = commits.iter().map(|(id, parents)| (*id, parents.as_slice())).collect();
    let followed: FxHashSet<ObjectId> = commits.iter().flat_map(|(_, parents)| parents).copied().collect();
    let count_from = |id: ObjectId| -> usize {
        let mut known: FxHashSet<ObjectId> = FxHashSet::default();
        let mut waiting: Vec<ObjectId> = vec![id];
        while let Some(id) = waiting.pop() {
            if let Some(parents) = parents.get(&id).filter(|_| known.insert(id)) {
                waiting.extend_from_slice(parents);
            }
        }
        known.len()
    };

    let named: FxHashSet<ObjectId> = deleted.iter().map(|(_, id)| *id).collect();
    let tips = commits.iter().map(|(id, _)| *id).filter(|id| !followed.contains(id) && !named.contains(id)).map(|id| (None, id));
    let places: Vec<(Option<String>, ObjectId)> =
        deleted.into_iter().map(|(name, id)| (Some(name), id)).chain(tips).collect();
    if places.is_empty() { return Ok(Vec::new()); }
    let ids: String = places.iter().map(|(_, id)| format!("{id}\n")).collect();
    let args: [&str; 6] =
        ["log", "--no-walk=unsorted", "--no-show-signature", "--ignore-missing", "--stdin", "--format=%H%x00%an%x00%ct%x00%s"];
    let output: Vec<u8> = command::read_with(workdir, &args, &ids)?;
    let output: Cow<'_, str> = text(&output);
    let mut known: FxHashMap<ObjectId, (&str, i64, &str)> = FxHashMap::default();
    for line in output.lines() {
        let mut fields = line.splitn(4, '\0');
        let (Some(id), Some(author), Some(time), Some(subject)) = (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        known.insert(ObjectId::from_hex(id.as_bytes())?, (author, time.parse().unwrap_or_default(), subject));
    }
    let lost = |(branch, id): (Option<String>, ObjectId)| -> Option<Lost> {
        // Git ends up deleting the oldest ones
        let (author, time, subject): (&str, i64, &str) = *known.get(&id)?;
        Some(Lost { id, subject: subject.to_owned(), author: author.to_owned(), time, branch, count: count_from(id) })
    };
    let mut lost: Vec<Lost> = places.into_iter().filter_map(lost).collect();
    lost.sort_by_key(|lost| std::cmp::Reverse(lost.time));
    lost.truncate(MAX_LOST);
    Ok(lost)
}

/// Branches that HEAD left and that do not exist anymore, with their last commit. The latest move comes first.
fn deleted_branches(moves: &[(ObjectId, &str)], refs: &Refs) -> Vec<(String, ObjectId)> {
    let mut known: FxHashSet<&str> = refs.of_kind(RefKind::Local).map(|branch| branch.name.as_str()).collect();
    let mut deleted: Vec<(String, ObjectId)> = Vec::new();
    for (index, (_, reason)) in moves.iter().enumerate() {
        let renamed: Option<&str> = reason.strip_prefix("Branch: renamed refs/heads/").and_then(|rest| rest.split(' ').next());
        // its commits are under its new name
        known.extend(renamed);
        let Some((name, _)) = reason.strip_prefix("checkout: moving from ").and_then(|rest| rest.split_once(" to ")) else { continue };
        let is_commit: bool = name.len() >= 7 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
        let is_elsewhere: bool = [RefKind::Remote, RefKind::Tag].into_iter().any(|kind| refs.find(kind, name).is_some());
        if name == "HEAD" || is_commit || is_elsewhere || name.contains(['~', '^', '@']) || !known.insert(name) { continue; }
        if let Some((id, _)) = moves.get(index + 1) {
            deleted.push((name.to_owned(), *id));
        }
    }
    deleted
}

pub fn restore(workdir: &Path, name: &str, id: &ObjectId) -> Result<()> {
    command::run(workdir, &["branch", "--no-track", name, &id.to_string()]).map(drop)
}
