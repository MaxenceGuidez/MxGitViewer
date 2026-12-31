//! Merges a branch as a single commit, which does not remember where it comes from.

use super::command;
use super::rewrite::{Outcome, with_backup};
use anyhow::{Context as _, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::Output;

/// Message to start from: the one of the only commit, or the name of the branch with the subject of each one.
pub fn suggested_message(workdir: &Path, branch: &str) -> Result<String> {
    let range: String = format!("HEAD..{branch}");
    let output: Vec<u8> =
        command::read(workdir, &["log", "--reverse", "--no-merges", "--no-show-signature", "-z", "--format=%B", &range, "--"])?;
    let output: std::borrow::Cow<'_, str> = String::from_utf8_lossy(&output);
    let messages: Vec<&str> = output.split('\0').map(str::trim).filter(|message| !message.is_empty()).collect();
    Ok(match messages.as_slice() {
        [] => branch.to_owned(),
        [message] => (*message).to_owned(),
        _ => {
            let subjects: Vec<String> =
                messages.iter().map(|message| format!("* {}", message.lines().next().unwrap_or_default())).collect();
            format!("{branch}\n\n{}", subjects.join("\n"))
        }
    })
}

/// Adds one commit with everything that the branch brings. Nothing changes when both sides conflict.
///
/// The commit is made aside: what is staged or not committed has no part in it.
pub fn merge(workdir: &Path, git_dir: &Path, branch: &str, message: &str) -> Result<Outcome> {
    let tree: String = merged_tree(workdir, branch)?;
    let current: Vec<u8> = command::read(workdir, &["rev-parse", "--verify", "HEAD^{tree}"])?;
    ensure!(String::from_utf8_lossy(&current).trim() != tree, "Your branch already has everything that this one brings");
    let directory: tempfile::TempDir = tempfile::tempdir()?;
    let file: PathBuf = directory.path().join("message.txt");
    std::fs::write(&file, message)?;
    let commit: String = commit(workdir, &tree, &file.to_string_lossy())?;
    with_backup(workdir, git_dir, false, || {
        command::run(workdir, &["merge", "--ff-only", "--quiet", &commit])?;
        Ok(Outcome::Done)
    })
}

/// Files of both sides together, in the objects of the repository only.
fn merged_tree(workdir: &Path, branch: &str) -> Result<String> {
    let args: [&str; 6] = ["merge-tree", "--write-tree", "--no-messages", "--name-only", "HEAD", branch];
    let output: Output = command::ask(workdir, &args)?;
    if output.status.code() == Some(1) {
        let text: String = String::from_utf8_lossy(&output.stdout).into_owned();
        let files: Vec<&str> = text.lines().skip(1).take_while(|line| !line.is_empty()).collect();
        bail!(
            "Both branches changed the same lines, so nothing was merged. Use the usual merge to resolve these conflicts\n{}",
            files.join("\n")
        );
    }
    let output: Vec<u8> = command::check(&args, output)?;
    let tree: String = String::from_utf8_lossy(&output).lines().next().unwrap_or_default().trim().to_owned();
    (!tree.is_empty()).then_some(tree).context("git merge-tree did not answer")
}

fn commit(workdir: &Path, tree: &str, message: &str) -> Result<String> {
    // the hook that checks messages can also change them
    command::run(workdir, &["hook", "run", "--ignore-missing", "commit-msg", "--", message])?;
    let is_signed: bool = command::read(workdir, &["config", "--type=bool", "--get", "commit.gpgSign"])
        .is_ok_and(|value| value.trim_ascii() == b"true");
    let mut args: Vec<&str> = vec!["commit-tree", tree, "-p", "HEAD", "-F", message];
    if is_signed {
        args.push("-S");
    }
    command::run(workdir, &args)
}
