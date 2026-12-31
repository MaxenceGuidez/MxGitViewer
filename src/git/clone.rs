use super::command::{configure, hide_console};
use crate::logs::{self, Kind, Noted as _};
use anyhow::{Context as _, Result, anyhow, bail};
use std::io::Read as _;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Folder that `git clone` would create for an address.
pub fn directory_name(url: &str) -> &str {
    let url: &str = url.trim().trim_end_matches(['/', '\\']);
    let name: &str = url.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    name.strip_suffix(".git").unwrap_or(name)
}

/// Clones a repository with its submodules, reporting each line of progress. Raising `is_cancelled` stops it at the next
/// one.
pub fn clone(url: &str, target: &Path, is_cancelled: &AtomicBool, report: impl Fn(String)) -> Result<()> {
    let is_free: bool = match std::fs::read_dir(target) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    if !is_free { bail!("{} already exists and is not empty", target.display()); }
    let was_there: bool = target.exists();
    let mut command: Command = Command::new("git");
    command.args(["clone", "--progress", "--", url]).arg(target);
    let mut result: Result<()> = follow(command, "git clone", is_cancelled, &report);
    if result.is_ok() && target.join(".gitmodules").exists() {
        let mut command: Command = Command::new("git");
        command.current_dir(target).args(["submodule", "update", "--init", "--recursive", "--progress"]);
        // the repository works without them, and offers them again
        let _ = follow(command, "git submodule update", is_cancelled, &report).noted("Cannot download the submodules");
    }
    if is_cancelled.load(Ordering::Relaxed) {
        // git does not clean up after itself when it is killed
        if !was_there {
            remove_released(target);
        }
        logs::info("The clone was cancelled");
        result = Err(anyhow!("Cancelled"));
    }
    result
}

/// Runs a command that tells its progress. Without its end, when it is cancelled.
fn follow(mut command: Command, name: &str, is_cancelled: &AtomicBool, report: &impl Fn(String)) -> Result<()> {
    configure(&mut command);
    hide_console(&mut command);
    let started: Instant = Instant::now();
    let args: Vec<String> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
    logs::write(Kind::Git, format_args!("git {}", args.join(" ")));
    let mut child: Child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot start git. Is it installed and in PATH?")?;
    let stderr: ChildStderr = child.stderr.take().context("stderr is piped")?;
    let errors: Vec<String> = read_progress(stderr, is_cancelled, report);
    if is_cancelled.load(Ordering::Relaxed) {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(());
    }
    if child.wait()?.success() {
        logs::write(Kind::Git, format_args!("{name} is done · {} ms", started.elapsed().as_millis()));
        return Ok(());
    }
    let errors: String = if errors.is_empty() { format!("{name} failed") } else { errors.join("\n") };
    logs::error(format_args!("{name} failed · {} ms\n{errors}", started.elapsed().as_millis()));
    bail!("{errors}")
}

/// Removes a folder that processes about to end may still be holding.
fn remove_released(directory: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(directory).is_ok() || !directory.exists() { return; }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Reports progress until the end, and returns the lines that are not progress.
fn read_progress(mut stderr: ChildStderr, is_cancelled: &AtomicBool, report: &impl Fn(String)) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line: Vec<u8> = Vec::new();
    let mut buffer: [u8; 1024] = [0; 1024];
    loop {
        let length: usize = stderr.read(&mut buffer).unwrap_or_default();
        if length == 0 || is_cancelled.load(Ordering::Relaxed) { break; }
        for &byte in &buffer[..length] {
            // progress rewrites its line with a carriage return
            if byte != b'\r' && byte != b'\n' {
                line.push(byte);
                continue;
            }
            let text: String = String::from_utf8_lossy(&line).trim().to_owned();
            line.clear();
            if text.is_empty() { continue; }
            if !text.contains('%') && !text.starts_with("Cloning into") {
                lines.push(text.clone());
            }
            report(text);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_named_after_the_repository() {
        let names: [&str; 5] = [
            "https://github.com/owner/project.git",
            "https://github.com/owner/project/",
            "git@github.com:owner/project.git",
            "git@host:project",
            r"D:\work\project",
        ];
        assert_eq!(names.map(directory_name), ["project"; 5]);
        assert_eq!(directory_name(""), "");
    }
}
