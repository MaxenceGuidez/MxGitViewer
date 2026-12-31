//! Brings the commits of the server, and joins them to the ones made here.

use super::command;
use crate::settings::PullMode;
use anyhow::Result;
use std::path::Path;

/// Settings of Git that tell how to join both sides. It refuses to choose without any of them.
const CHOICES: &str = r"^(pull\.rebase|pull\.ff|branch\..*\.rebase)$";

pub fn pull(workdir: &Path, mode: PullMode) -> Result<()> {
    let has_choice = || command::read(workdir, &["config", "--get-regexp", CHOICES]).is_ok();
    let options: &[&str] = match mode {
        PullMode::Git if has_choice() => &[],
        PullMode::Git => &["--no-rebase"],
        PullMode::Merge => &["--no-rebase", "--ff"],
        // changes that are not committed would stop it, and merges made here would be lost
        PullMode::Rebase => &["--rebase=merges", "--autostash"],
    };
    command::run(workdir, &[&["pull", "--no-edit"], options].concat()).map(drop)
}
