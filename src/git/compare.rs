//! What a branch has and another one does not: its commits, and the files they changed since both parted.

use super::command;
use super::details::{self, Renames};
use super::status::FileChange;
use anyhow::{Context as _, Result};
use gix::ObjectId;
use std::path::Path;

/// Commits listed for each side.
const LISTED: usize = 100;

/// Branch, tag or commit, as the user knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub id: ObjectId,
}

/// Commits that only one side has, the latest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Own {
    pub commits: Vec<(ObjectId, String)>,
    /// All of them, even the ones that are not listed.
    pub count: usize,
}

#[derive(Clone, Debug)]
pub struct Comparison {
    pub from: Place,
    /// The one that is looked at.
    pub to: Place,
    /// Last commit that both have.
    pub base: ObjectId,
    pub only_from: Own,
    pub only_to: Own,
    /// What `to` changed since `base`.
    pub changes: Vec<FileChange>,
}

/// Compares two places. The one that brings something is looked at, when the other one brings nothing.
pub fn read(repo: &gix::Repository, workdir: &Path, from: Place, to: Place) -> Result<Comparison> {
    let base: Vec<u8> = command::read(workdir, &["merge-base", &from.id.to_string(), &to.id.to_string()])
        .ok()
        .context("These two have no commit in common")?;
    let base: ObjectId = ObjectId::from_hex(base.trim_ascii())?;
    let range: String = format!("{}...{}", from.id, to.id);
    let args: [&str; 5] = ["log", "--no-show-signature", "--left-right", "--format=%m%H %s", &range];
    let (mut only_from, mut only_to): (Own, Own) = Default::default();
    for line in String::from_utf8_lossy(&command::read(workdir, &args)?).lines() {
        let (side, rest): (&mut Own, &str) = match (line.strip_prefix('<'), line.strip_prefix('>')) {
            (Some(rest), _) => (&mut only_from, rest),
            (_, Some(rest)) => (&mut only_to, rest),
            _ => continue,
        };
        side.count += 1;
        if side.count > LISTED { continue; }
        let (id, subject): (&str, &str) = rest.split_once(' ').unwrap_or((rest, ""));
        side.commits.push((ObjectId::from_hex(id.as_bytes())?, subject.to_owned()));
    }
    let (mut from, mut to): (Place, Place) = (from, to);
    if only_to.count == 0 && only_from.count > 0 {
        std::mem::swap(&mut from, &mut to);
        std::mem::swap(&mut only_from, &mut only_to);
    }
    let changes: Vec<FileChange> = details::changes_between(repo, Some(base), to.id, Renames::Similar)?;
    Ok(Comparison { from, to, base, only_from, only_to, changes })
}
