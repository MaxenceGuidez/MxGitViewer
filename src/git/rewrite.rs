//! Rewrites the last commits of the current branch, and remembers where it was before.

use super::command::{self, CommitRequest};
use super::storage_in;
use anyhow::{Context as _, Result, bail, ensure};
use gix::ObjectId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Output;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pick,
    /// Same one, with a stop after it to change its files.
    Edit,
    /// Joins the commit before it, with both messages.
    Squash,
    /// Same one, without its message.
    Fixup,
    Drop,
}

impl Action {
    pub fn joins(self) -> bool {
        matches!(self, Self::Squash | Self::Fixup)
    }

    /// Whether the commit is still one of its own afterwards.
    pub fn stays(self) -> bool {
        matches!(self, Self::Pick | Self::Edit)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: ObjectId,
    pub action: Action,
    /// Message of the commit, then the one it gets.
    pub original: String,
    pub message: String,
}

impl Step {
    pub fn is_reworded(&self) -> bool {
        self.message.trim_end() != self.original.trim_end()
    }
}

/// New version of the last commits, oldest first.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Last commit when the plan was made: nothing is done once it is another one.
    pub head: ObjectId,
    /// The commits as they are.
    pub line: Vec<ObjectId>,
    /// Same ones, in their new order.
    pub steps: Vec<Step>,
    /// Commits that a remote has can change too.
    pub includes_pushed: bool,
}

impl Plan {
    /// How many of the oldest commits stay the same.
    pub fn untouched(&self) -> usize {
        let kept: usize = self
            .steps
            .iter()
            .zip(&self.line)
            .take_while(|(step, id)| step.id == **id && step.action == Action::Pick && !step.is_reworded())
            .count();
        let is_joined: bool =
            self.steps[kept..].iter().find(|step| step.action != Action::Drop).is_some_and(|step| step.action.joins());
        if is_joined { kept.saturating_sub(1) } else { kept }
    }

    /// Why git could not follow the plan.
    pub fn problem(&self) -> Option<&'static str> {
        let mut kept = self.steps.iter().filter(|step| step.action != Action::Drop);
        if kept.next().is_some_and(|step| step.action.joins()) {
            return Some("The oldest commit has none before it to join");
        }
        self.messages().iter().flatten().any(|message| message.trim().is_empty()).then_some("A commit needs a message")
    }

    /// Message of each commit that is left, when it changes.
    fn messages(&self) -> Vec<Option<String>> {
        let mut commits: Vec<(Vec<&str>, bool)> = Vec::new();
        for step in &self.steps {
            match (step.action, commits.last_mut()) {
                (Action::Pick | Action::Edit, _) => commits.push((vec![step.message.trim()], step.is_reworded())),
                (Action::Squash, Some((messages, is_changed))) => {
                    messages.push(step.message.trim());
                    *is_changed = true;
                }
                _ => {}
            }
        }
        commits.into_iter().map(|(messages, is_changed)| is_changed.then(|| messages.join("\n\n"))).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The user has to resolve them, then to continue.
    Conflicts,
    /// A rebase waits after a commit for the user to change it, then to continue.
    Stopped,
    /// Changes that were not committed conflict with the new commits. They are in the stashes too.
    Stashed,
}

/// Where a branch was before it was last rewritten.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    #[serde(with = "hexadecimal")]
    pub before: ObjectId,
    /// Unknown as long as conflicts are left.
    #[serde(with = "optional_hexadecimal")]
    pub after: Option<ObjectId>,
    /// What the commits changed went back to the changes to commit.
    is_soft: bool,
    /// Going back only adds commits to the ones that are left.
    #[serde(default)]
    pub holds_after: bool,
}

mod hexadecimal {
    use super::ObjectId;
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(id: &ObjectId, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(id)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ObjectId, D::Error> {
        ObjectId::from_hex(String::deserialize(deserializer)?.as_bytes()).map_err(D::Error::custom)
    }
}

mod optional_hexadecimal {
    use super::ObjectId;
    use serde::{Deserialize as _, Deserializer, Serialize as _, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(id: &Option<ObjectId>, serializer: S) -> Result<S::Ok, S::Error> {
        id.map(|id| id.to_string()).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<ObjectId>, D::Error> {
        let id: Option<String> = Option::deserialize(deserializer)?;
        id.map(|id| ObjectId::from_hex(id.as_bytes()).map_err(D::Error::custom)).transpose()
    }
}

/// Backups by branch.
pub type Backups = BTreeMap<String, Backup>;

fn backups_file(git_dir: &Path) -> PathBuf {
    storage_in(git_dir).join("rewrites.json")
}

pub fn read_backups(git_dir: &Path) -> Backups {
    std::fs::read(backups_file(git_dir)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

/// Same ones, once those of the rebases that ended on their own, after conflicts, know where they ended.
pub fn settle_backups(workdir: &Path, git_dir: &Path) -> Backups {
    let mut backups: Backups = read_backups(git_dir);
    let is_settled: bool = backups.values().all(|backup| backup.after.is_some());
    if is_settled || git_dir.join("rebase-merge").exists() { return backups; }
    let args: [&str; 5] = ["reflog", "show", "--max-count=100", "--format=%H %gs", "HEAD"];
    let moves: Vec<u8> = command::read(workdir, &args).unwrap_or_default();
    let after: Option<ObjectId> = String::from_utf8_lossy(&moves)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(_, reason)| reason.starts_with("rebase (finish)") || reason.starts_with("rebase (abort)"))
        .filter(|(_, reason)| reason.starts_with("rebase (finish)"))
        .and_then(|(id, _)| ObjectId::from_hex(id.as_bytes()).ok());
    // nothing was rewritten when it was given up
    backups.retain(|_, backup| {
        backup.after = backup.after.or(after);
        backup.after.is_some()
    });
    let _ = write_backups(git_dir, &backups);
    backups
}

fn write_backups(git_dir: &Path, backups: &Backups) -> Result<()> {
    let file: PathBuf = backups_file(git_dir);
    std::fs::create_dir_all(storage_in(git_dir))?;
    std::fs::write(&file, serde_json::to_vec_pretty(backups)?).with_context(|| format!("Cannot write {}", file.display()))
}

pub fn head(workdir: &Path) -> Result<ObjectId> {
    let id: Vec<u8> = command::read(workdir, &["rev-parse", "--verify", "HEAD"])?;
    Ok(ObjectId::from_hex(id.trim_ascii())?)
}

fn ensure_head(workdir: &Path, expected: ObjectId) -> Result<()> {
    ensure!(head(workdir)? == expected, "The branch moved meanwhile, nothing was done. Try again.");
    Ok(())
}

/// Name of the current branch, as backups know it.
fn current_branch(workdir: &Path) -> String {
    let name: Vec<u8> = command::read(workdir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
    match String::from_utf8_lossy(&name).trim() {
        "" => "HEAD".to_owned(),
        name => name.to_owned(),
    }
}

/// Runs what moves the current branch, once the place where it is was written down.
pub(super) fn with_backup(
    workdir: &Path,
    git_dir: &Path,
    is_soft: bool,
    job: impl FnOnce() -> Result<Outcome>,
) -> Result<Outcome> {
    let (branch, before): (String, ObjectId) = (current_branch(workdir), head(workdir)?);
    let previous: Backups = read_backups(git_dir);
    let mut backups: Backups = previous.clone();
    backups.insert(branch.clone(), Backup { before, after: None, is_soft, holds_after: false });
    write_backups(git_dir, &backups)?;
    let result: Result<Outcome> = job();
    let after: Option<ObjectId> = match &result {
        Ok(Outcome::Conflicts | Outcome::Stopped) => return result,
        _ => head(workdir).ok(),
    };
    match backups.get_mut(&branch) {
        Some(backup) if after != Some(before) => {
            backup.after = after;
            backup.holds_after = after.is_some_and(|after| {
                let args: [&str; 4] = ["merge-base", "--is-ancestor", &after.to_string(), &before.to_string()];
                command::read(workdir, &args).is_ok()
            });
        }
        _ => backups = previous,
    }
    write_backups(git_dir, &backups)?;
    result
}

/// Moves the current branch to another commit. `mode` is the one of `git reset`.
pub fn reset(workdir: &Path, git_dir: &Path, mode: &str, target: ObjectId) -> Result<()> {
    with_backup(workdir, git_dir, mode == "--soft", || {
        command::run(workdir, &["reset", mode, &target.to_string()])?;
        Ok(Outcome::Done)
    })
    .map(drop)
}

/// Whole message of a commit.
pub fn message(workdir: &Path, id: ObjectId) -> Result<String> {
    let message: Vec<u8> = command::read(workdir, &["log", "-1", "--no-show-signature", "--format=%B", &id.to_string()])?;
    Ok(String::from_utf8_lossy(&message).trim().to_owned())
}

/// Puts changes in the last commit, `expected`, which `request` has to ask for.
pub fn amend(
    workdir: &Path,
    git_dir: &Path,
    request: &CommitRequest<'_>,
    expected: ObjectId,
    includes_pushed: bool,
) -> Result<()> {
    ensure!(request.is_amending && !request.merging, "Only the last commit can be amended");
    ensure_head(workdir, expected)?;
    ensure!(includes_pushed || !is_on_a_remote(workdir, &expected)?, "These commits are already pushed");
    with_backup(workdir, git_dir, true, || command::commit(workdir, request).map(|()| Outcome::Done)).map(drop)
}

/// Puts the branch back where it was. Doing it twice changes nothing.
pub fn restore(workdir: &Path, git_dir: &Path, expected: ObjectId) -> Result<()> {
    ensure_head(workdir, expected)?;
    let branch: String = current_branch(workdir);
    let backup: Backup = read_backups(git_dir).remove(&branch).context("There is nothing to go back to")?;
    // never takes away what is not committed
    let mode: &str = if backup.is_soft { "--soft" } else { "--keep" };
    with_backup(workdir, git_dir, backup.is_soft, || {
        command::run(workdir, &["reset", mode, &backup.before.to_string()])
            .context("Commit or stash your changes first: they are in the way")?;
        Ok(Outcome::Done)
    })
    .map(drop)
}

/// Commits after `base`, oldest first, with their whole message.
pub fn read_steps(workdir: &Path, line: &[ObjectId]) -> Result<Vec<Step>> {
    let ids: String = line.iter().map(|id| format!("{id}\n")).collect();
    let output: Vec<u8> =
        command::read_with(workdir, &["log", "--no-walk=unsorted", "-z", "--format=%H%n%B", "--stdin"], &ids)?;
    let steps: Vec<Step> = String::from_utf8_lossy(&output)
        .split('\0')
        .filter_map(|commit| {
            let (id, message) = commit.split_once('\n')?;
            let message: String = message.trim_end().to_owned();
            let id: ObjectId = ObjectId::from_hex(id.as_bytes()).ok()?;
            Some(Step { id, action: Action::Pick, original: message.clone(), message })
        })
        .collect();
    ensure!(steps.iter().map(|step| step.id).eq(line.iter().copied()), "These commits could not be read");
    Ok(steps)
}

/// Whether a remote had the commit when it was last fetched.
fn is_on_a_remote(workdir: &Path, id: &ObjectId) -> Result<bool> {
    let id: String = id.to_string();
    let args: [&str; 6] = ["for-each-ref", "--count=1", "--format=%(refname)", "--contains", &id, "refs/remotes"];
    Ok(!command::read(workdir, &args)?.trim_ascii().is_empty())
}

pub fn rewrite(workdir: &Path, git_dir: &Path, plan: &Plan) -> Result<Outcome> {
    if let Some(problem) = plan.problem() { bail!(problem); }
    let untouched: usize = plan.untouched();
    if untouched == plan.steps.len() { return Ok(Outcome::Done); }
    ensure_head(workdir, plan.head)?;
    if !plan.includes_pushed {
        ensure!(!is_on_a_remote(workdir, &plan.line[untouched])?, "These commits are already pushed");
    }
    with_backup(workdir, git_dir, false, || {
        let directory: PathBuf = storage_in(git_dir).join("rebase");
        // messages of the last rebase, unless one is still going on: git refuses another one then
        if !git_dir.join("rebase-merge").exists() {
            let _ = std::fs::remove_dir_all(&directory);
        }
        std::fs::create_dir_all(&directory)?;
        let changed: Plan =
            Plan { line: plan.line[untouched..].to_vec(), steps: plan.steps[untouched..].to_vec(), ..*plan };
        match &changed.steps[..] {
            // nothing but the last message: files are left alone
            [step] if step.action == Action::Pick => {
                let message: PathBuf = directory.join("message.txt");
                std::fs::write(&message, &step.message)?;
                let message: String = message.to_string_lossy().into_owned();
                command::run(workdir, &["commit", "--amend", "--only", "--allow-empty", "--quiet", "-F", &message])?;
                Ok(Outcome::Done)
            }
            _ => rebase(workdir, git_dir, &directory, &changed),
        }
    })
}

/// Words of a shell, which git runs its editors with.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\\', "/").replace('\'', r"'\''"))
}

/// List that git follows. Messages are written with `exec`, so that they survive conflicts.
fn write_todo(directory: &Path, plan: &Plan) -> Result<PathBuf> {
    let mut messages = plan.messages().into_iter().enumerate();
    let mut todo: String = String::new();
    let mut finish = |todo: &mut String, is_started: bool| -> Result<()> {
        if !is_started { return Ok(()); }
        if let Some((index, Some(message))) = messages.next() {
            let file: PathBuf = directory.join(format!("{index}.txt"));
            std::fs::write(&file, message)?;
            todo.push_str(&format!("exec git commit --amend --allow-empty --quiet -F {}\n", quoted(&file)));
        }
        Ok(())
    };
    let mut is_started: bool = false;
    for Step { id, action, .. } in &plan.steps {
        if action.stays() {
            finish(&mut todo, is_started)?;
            is_started = true;
        }
        let word: &str = match action {
            Action::Pick => "pick",
            Action::Edit => "edit",
            Action::Squash | Action::Fixup => "fixup",
            Action::Drop => "drop",
        };
        todo.push_str(&format!("{word} {id}\n"));
    }
    finish(&mut todo, is_started)?;
    let file: PathBuf = directory.join("todo");
    std::fs::write(&file, todo)?;
    Ok(file)
}

fn rebase(workdir: &Path, git_dir: &Path, directory: &Path, plan: &Plan) -> Result<Outcome> {
    let todo: PathBuf = write_todo(directory, plan)?;
    let parent: String = format!("{}^", plan.line[0]);
    let has_parent: bool = command::read(workdir, &["rev-parse", "--verify", "--quiet", &parent]).is_ok();
    let args: Vec<&str> = [
        "-c", "rebase.missingCommitsCheck=ignore",
        "-c", "rebase.autoSquash=false",
        "-c", "rebase.updateRefs=false",
        "-c", "rebase.rebaseMerges=false",
        "rebase", "--interactive", "--autostash", "--empty=drop",
    ]
    .into_iter()
    .chain([if has_parent { &parent } else { "--root" }])
    .collect();
    let last_stash = || command::read(workdir, &["rev-parse", "--verify", "--quiet", "refs/stash"]).unwrap_or_default();
    let stash: Vec<u8> = last_stash();
    let output: Output = command::run_with_todo(workdir, &args, &format!("cp {}", quoted(&todo)))?;
    let text: String =
        [&output.stderr, &output.stdout].map(|text| String::from_utf8_lossy(text).trim().to_owned()).join("\n");
    let is_stopped: bool = git_dir.join("rebase-merge").exists();
    if output.status.success() && !is_stopped {
        // git only keeps what it set aside when it conflicts, and its words change with its versions
        return Ok(if last_stash() == stash { Outcome::Done } else { Outcome::Stashed });
    }
    if output.status.success() { return Ok(Outcome::Stopped); }
    if is_stopped {
        let conflicts: Vec<u8> = command::read(workdir, &["diff", "--name-only", "--diff-filter=U"])?;
        if !conflicts.is_empty() || text.contains("could not apply") { return Ok(Outcome::Conflicts); }
        // such as a hook that refuses a message
        command::run(workdir, &["rebase", "--abort"])?;
    }
    bail!("git rebase failed, nothing changed\n{}", text.trim())
}

/// Whether a rebase waits for the user to change the commit it just made.
pub fn is_editing(git_dir: &Path) -> bool {
    git_dir.join("rebase-merge/amend").exists()
}

/// Goes on with a rebase that waits after a commit. What changed since then goes in this commit, along with `added`.
pub fn proceed_edited(workdir: &Path, added: &[String]) -> Result<()> {
    command::run(workdir, &["add", "--update"])?;
    command::run_on_paths(workdir, &["add"], added)?;
    command::run(workdir, &["rebase", "--continue"]).map(drop)
}

/// Replaces a branch of a remote with the current one, unless it moved since the user looked at it.
pub fn force_push(workdir: &Path, remote: &str, branch: &str, expected: ObjectId) -> Result<()> {
    let lease: String = format!("--force-with-lease=refs/heads/{branch}:{expected}");
    match command::run(workdir, &["push", &lease, remote, &format!("HEAD:refs/heads/{branch}")]) {
        Err(error) if format!("{error:#}").contains("stale info") => {
            bail!("Someone pushed to {remote}/{branch} meanwhile, nothing was sent. Fetch to see what is new.")
        }
        result => result.map(drop),
    }
}
