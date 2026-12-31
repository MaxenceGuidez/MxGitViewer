use super::diff::{self, RowSelection};
use super::status::FileChange;
use crate::logs::{self, Kind};
use anyhow::{Context as _, Result, bail};
use gix::ObjectId;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

fn command(workdir: &Path) -> Command {
    let mut command: Command = Command::new("git");
    command.current_dir(workdir);
    configure(&mut command);
    hide_console(&mut command);
    command
}

pub(super) fn configure(command: &mut Command) {
    command
        // never block on a console prompt nobody can see
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env("LC_ALL", "C.UTF-8");
}

pub(super) fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Paths that are written with the command that is given them.
const NOTED_PATHS: usize = 20;

/// Writes what a command answered, and how long it took. `input` is what it read, paths most of the time.
pub(super) fn note(workdir: &Path, args: &[&str], input: Option<&[u8]>, started: Instant, output: std::io::Result<&Output>) {
    let mut text: String = noted_command(args);
    let folder: String = workdir.file_name().unwrap_or(workdir.as_os_str()).to_string_lossy().into_owned();
    text.push_str(&format!(" · {folder} · {} ms", started.elapsed().as_millis()));
    let kind: Kind = match output {
        Ok(output) if output.status.success() => Kind::Git,
        Ok(output) => {
            text.push_str(&format!(" · exit code {}", output.status.code().unwrap_or(-1)));
            let errors: std::borrow::Cow<'_, str> = String::from_utf8_lossy(&output.stderr);
            if !errors.trim().is_empty() {
                text.push('\n');
                text.push_str(errors.trim());
            }
            // many commands only answer no this way, and nobody asked for the one that comes back every minute
            let is_expected: bool = errors.trim().is_empty() || args.contains(&"--no-write-fetch-head");
            if is_expected { Kind::Git } else { Kind::Warning }
        }
        Err(error) => {
            text.push_str(&format!(" · {error}"));
            Kind::Error
        }
    };
    if let Some(paths) = input.filter(|input| args.contains(&"--pathspec-file-nul") && !input.is_empty()) {
        let paths: Vec<&[u8]> = paths.split(|byte| *byte == 0).collect();
        for path in paths.iter().take(NOTED_PATHS) {
            text.push('\n');
            text.push_str(&String::from_utf8_lossy(path));
        }
        if paths.len() > NOTED_PATHS {
            text.push_str(&format!("\n… {} more", paths.len() - NOTED_PATHS));
        }
    }
    logs::write(kind, text);
}

/// A command as the logs show it. What people write in their messages stays out.
fn noted_command(args: &[&str]) -> String {
    let mut text: String = String::from("git");
    let mut before: &str = "";
    for arg in args {
        let is_message: bool = matches!(before, "--message" | "user.name" | "user.email") || (before == "-m" && args.contains(&"stash"));
        text.push(' ');
        match arg {
            _ if is_message => text.push('…'),
            _ if arg.starts_with("--message=") => text.push_str("--message=…"),
            _ if arg.contains(char::is_whitespace) => text.push_str(&format!("{arg:?}")),
            _ => text.push_str(arg),
        }
        before = arg;
    }
    text
}

/// What a command may write to.
#[derive(Clone, Copy)]
enum Target<'a> {
    Nothing,
    Repository,
    /// The repository, with another file in place of its index.
    Index(&'a Path),
}

fn execute(workdir: &Path, args: &[&str], input: Option<&[u8]>, target: Target<'_>) -> Result<Output> {
    let started: Instant = Instant::now();
    let output: std::io::Result<Output> = start(workdir, args, input, target);
    note(workdir, args, input, started, output.as_ref().map_err(|error| std::io::Error::new(error.kind(), error.to_string())));
    output.context("Cannot start git. Is it installed and in PATH?")
}

fn start(workdir: &Path, args: &[&str], input: Option<&[u8]>, target: Target<'_>) -> std::io::Result<Output> {
    let mut command: Command = command(workdir);
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    match target {
        Target::Nothing => {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        Target::Repository => {}
        Target::Index(index) => {
            command.env("GIT_INDEX_FILE", index);
        }
    }
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child: std::process::Child = command.spawn()?;
    let writer: Option<std::thread::JoinHandle<()>> = input.map(|input| {
        let input: Vec<u8> = input.to_vec();
        let mut stdin: std::process::ChildStdin = child.stdin.take().expect("stdin is piped");
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    let output: Output = child.wait_with_output()?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(output)
}

/// Runs a command whose exit code is an answer, not only a success or a failure.
pub(super) fn ask(workdir: &Path, args: &[&str]) -> Result<Output> {
    execute(workdir, args, None, Target::Repository)
}

pub(super) fn check(args: &[&str], output: Output) -> Result<Vec<u8>> {
    if output.status.success() { return Ok(output.stdout); }
    let stderr: String = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout: String = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let message: String = match (stderr.is_empty(), stdout.is_empty()) {
        (false, false) => format!("{stderr}\n{stdout}"),
        (false, true) => stderr,
        (true, false) => stdout,
        (true, true) => format!("exit code {}", output.status.code().unwrap_or(-1)),
    };
    bail!("git {} failed\n{message}", args.first().unwrap_or(&""))
}

/// Runs a query that must not touch the repository.
pub fn read(workdir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    check(args, execute(workdir, args, None, Target::Nothing)?)
}

/// Same as [`read`], with what the command reads from stdin.
pub fn read_with(workdir: &Path, args: &[&str], input: &str) -> Result<Vec<u8>> {
    check(args, execute(workdir, args, Some(input.as_bytes()), Target::Nothing)?)
}

/// Same as [`read`], line by line while the command runs. Returns false once `each` does, which ends the command.
pub(super) fn read_lines(workdir: &Path, args: &[&str], mut each: impl FnMut(&str) -> bool) -> Result<bool> {
    let started: Instant = Instant::now();
    let mut child: std::process::Child = command(workdir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot start git. Is it installed and in PATH?")?;
    let mut errors: std::process::ChildStderr = child.stderr.take().context("stderr is piped")?;
    let errors: std::thread::JoinHandle<Vec<u8>> = std::thread::spawn(move || {
        let mut text: Vec<u8> = Vec::new();
        let _ = errors.read_to_end(&mut text);
        text
    });
    let mut output: BufReader<std::process::ChildStdout> = BufReader::new(child.stdout.take().context("stdout is piped")?);
    let mut line: Vec<u8> = Vec::new();
    while output.read_until(b'\n', &mut line)? > 0 {
        if !each(String::from_utf8_lossy(&line).trim_end_matches('\n')) {
            let _ = child.kill();
            let _ = child.wait();
            logs::write(Kind::Git, format_args!("git {} · stopped after {} ms", args.join(" "), started.elapsed().as_millis()));
            return Ok(false);
        }
        line.clear();
    }
    let status: std::process::ExitStatus = child.wait()?;
    let output: Output = Output { status, stdout: Vec::new(), stderr: errors.join().unwrap_or_default() };
    note(workdir, args, None, started, Ok(&output));
    check(args, output)?;
    Ok(true)
}

/// Runs a command that changes the repository.
pub fn run(workdir: &Path, args: &[&str]) -> Result<String> {
    let output: Vec<u8> = check(args, execute(workdir, args, None, Target::Repository)?)?;
    Ok(String::from_utf8_lossy(&output).trim().to_owned())
}

/// Runs an interactive rebase. `editor` is the shell command that writes the list of its steps.
pub(super) fn run_with_todo(workdir: &Path, args: &[&str], editor: &str) -> Result<Output> {
    let started: Instant = Instant::now();
    let mut command: Command = command(workdir);
    command.args(args).stdin(Stdio::null()).env("GIT_SEQUENCE_EDITOR", editor);
    let output: Output = command.output().context("Cannot start git. Is it installed and in PATH?")?;
    note(workdir, args, None, started, Ok(&output));
    Ok(output)
}

/// Looks at the remotes without ever asking the user for anything.
pub fn fetch_quietly(workdir: &Path) -> Result<()> {
    let args: [&str; 6] =
        ["fetch", "--all", "--quiet", "--no-write-fetch-head", "--no-auto-maintenance", "--no-recurse-submodules"];
    ask_quietly(workdir, &args).map(drop)
}

/// Asks something to a remote, which gets no answer when the user would have to sign in.
pub(super) fn ask_quietly(workdir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    const OPTIONS: [&str; 8] = [
        "-c", "core.askPass=",
        "-c", "credential.interactive=false",
        // a dead connection must not keep the next commands waiting
        "-c", "http.lowSpeedLimit=1000",
        "-c", "http.lowSpeedTime=15",
    ];
    let mut command: Command = command(workdir);
    let started: Instant = Instant::now();
    command
        .args(OPTIONS)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("SSH_ASKPASS_REQUIRE", "never");
    let output: Output = command.output().context("Cannot start git. Is it installed and in PATH?")?;
    // the options before it are always the same
    note(workdir, args, None, started, Ok(&output));
    check(args, output)
}

/// Same as [`run`], feeding NUL-separated paths through stdin.
///
/// Avoids the Windows command line length limit on large selections.
pub fn run_on_paths(workdir: &Path, args: &[&str], paths: &[String]) -> Result<()> {
    write_paths(workdir, args, paths, Target::Repository)
}

fn write_paths(workdir: &Path, args: &[&str], paths: &[String], target: Target<'_>) -> Result<()> {
    if paths.is_empty() { return Ok(()); }
    let mut full: Vec<&str> = vec!["--literal-pathspecs"];
    full.extend_from_slice(args);
    full.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    check(args, execute(workdir, &full, Some(paths.join("\0").as_bytes()), target)?)?;
    Ok(())
}

pub struct CommitRequest<'a> {
    pub message: &'a str,
    /// Every path to commit, both sides of a rename included.
    pub paths: Vec<String>,
    pub untracked: Vec<String>,
    /// Files that Git stops following while they stay on the disk, absent from `paths`: it would take them back.
    pub unfollowed: Vec<String>,
    /// Files of which only some rows are committed, absent from `paths`.
    pub partial: Vec<(FileChange, RowSelection)>,
    pub merging: bool,
    /// The last commit takes these changes, in place of a new one.
    pub is_amending: bool,
}

pub fn commit(workdir: &Path, request: &CommitRequest<'_>) -> Result<()> {
    let has_head: bool = read(workdir, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    let partial: Vec<u8> = partial_entries(workdir, &request.partial, has_head)?;
    run_on_paths(workdir, &["add"], &request.untracked)?;
    let mut message: tempfile::NamedTempFile = tempfile::NamedTempFile::new()?;
    message.write_all(request.message.as_bytes())?;
    message.flush()?;
    let message_path: String = message.path().to_string_lossy().into_owned();
    let mut args: Vec<&str> = vec!["commit", "--quiet", "-F", &message_path];
    if request.is_amending {
        args.push("--amend");
        // nothing but its message changes
        if request.paths.is_empty() && request.unfollowed.is_empty() && request.partial.is_empty() {
            args.push("--allow-empty");
        }
    }
    if request.merging {
        // git refuses partial commits while a merge is in progress
        run_on_paths(workdir, &["add", "--all"], &request.paths)?;
        stage_entries(workdir, &partial, Target::Repository)?;
        run(workdir, &args)?;
        return Ok(());
    }
    if !request.partial.is_empty() || !request.unfollowed.is_empty() {
        return commit_partially(workdir, request, &partial, &args, has_head);
    }
    args.push("--only");
    if request.paths.is_empty() { return run(workdir, &args).map(drop); }
    run_on_paths(workdir, &args, &request.paths)
}

/// Commits from a copy of the index, the way `git commit --only` does.
///
/// Whatever else is staged stays staged and out of the commit.
fn commit_partially(
    workdir: &Path,
    request: &CommitRequest<'_>,
    partial: &[u8],
    args: &[&str],
    has_head: bool,
) -> Result<()> {
    let directory: tempfile::TempDir = tempfile::tempdir()?;
    let copy: PathBuf = directory.path().join("index");
    let target: Target<'_> = Target::Index(&copy);
    if has_head {
        copy_index(workdir, &copy)?;
    }
    write_paths(workdir, &["add", "--all"], &request.paths, target)?;
    write_paths(workdir, &["rm", "--cached", "--quiet", "--force", "--ignore-unmatch"], &request.unfollowed, target)?;
    stage_entries(workdir, partial, target)?;
    check(args, execute(workdir, args, None, target)?)?;

    let mut committed: Vec<String> = [request.paths.as_slice(), &request.unfollowed].concat();
    committed.extend(request.partial.iter().flat_map(|(change, _)| change.all_paths()).cloned());
    run_on_paths(workdir, &["reset", "--quiet"], &committed)
}

/// Makes an index with the files of the last commit, and nothing of what is staged.
fn copy_index(workdir: &Path, copy: &Path) -> Result<()> {
    let index: String = String::from_utf8_lossy(&read(workdir, &["rev-parse", "--git-path", "index"])?).trim().to_owned();
    let index: PathBuf = workdir.join(index);
    if index.exists() {
        // keeps file times, git would hash the whole tree again without them
        std::fs::copy(index, copy)?;
    }
    // -i: the working tree has no say in this
    let reset: [&str; 4] = ["read-tree", "--reset", "-i", "HEAD"];
    check(&reset, execute(workdir, &reset, None, Target::Index(copy))?).map(drop)
}

/// Runs `git diff --cached` as if only these files were staged, whole. The real index is left alone.
pub(super) fn read_changes(workdir: &Path, args: &[&str], paths: &[String]) -> Result<Vec<u8>> {
    let directory: tempfile::TempDir = tempfile::tempdir()?;
    let copy: PathBuf = directory.path().join("index");
    if read(workdir, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        copy_index(workdir, &copy)?;
    }
    write_paths(workdir, &["add", "--all"], paths, Target::Index(&copy))?;
    check(args, execute(workdir, args, None, Target::Index(&copy))?)
}

/// Puts a file back on the disk as it was in a commit. Nothing is staged.
pub fn restore_version(workdir: &Path, commit: &ObjectId, path: &str) -> Result<()> {
    run_on_paths(workdir, &["restore", &format!("--source={commit}"), "--worktree"], &[path.to_owned()])
}

/// Whether what is on the disk is in the last commit, so that writing over it loses nothing.
pub fn is_committed(workdir: &Path, path: &str) -> Result<bool> {
    let args: [&str; 7] = ["--literal-pathspecs", "status", "--porcelain", "--ignored", "--untracked-files=all", "--", path];
    Ok(read(workdir, &args)?.is_empty())
}

/// Writes a tree with these files as they are on the disk, over the ones of the last commit or alone. The real index is
/// left alone.
pub(super) fn tree_with(workdir: &Path, is_over_head: bool, added: &[String], removed: &[String]) -> Result<String> {
    let directory: tempfile::TempDir = tempfile::tempdir()?;
    let copy: PathBuf = directory.path().join("index");
    if is_over_head {
        copy_index(workdir, &copy)?;
    }
    write_paths(workdir, &["add", "--all"], added, Target::Index(&copy))?;
    write_paths(workdir, &["rm", "--cached", "--quiet", "--force"], removed, Target::Index(&copy))?;
    let write: [&str; 1] = ["write-tree"];
    let tree: Vec<u8> = check(&write, execute(workdir, &write, None, Target::Index(&copy))?)?;
    Ok(String::from_utf8_lossy(&tree).trim().to_owned())
}

/// Writes the selected content of each file, as input for `update-index`.
fn partial_entries(workdir: &Path, files: &[(FileChange, RowSelection)], has_head: bool) -> Result<Vec<u8>> {
    let mut entries: Vec<u8> = Vec::new();
    for (change, selection) in files {
        let content: Vec<u8> = diff::select_rows(workdir, change, selection, has_head)?;
        let hash: [&str; 3] = ["hash-object", "-w", "--stdin"];
        let id: Vec<u8> = check(&hash, execute(workdir, &hash, Some(&content), Target::Repository)?)?;
        let staged: Vec<u8> = read(workdir, &["--literal-pathspecs", "ls-files", "--stage", "-z", "--", &change.path])?;
        let mode: &[u8] = staged.get(..6).unwrap_or(b"100644");
        entries.extend_from_slice(mode);
        entries.push(b' ');
        entries.extend_from_slice(id.trim_ascii());
        entries.push(b'\t');
        entries.extend_from_slice(change.path.as_bytes());
        entries.push(0);
        if let Some(old_path) = &change.old_path {
            // mode 0 removes the path
            entries.extend_from_slice(format!("0 {}\t{old_path}\0", "0".repeat(40)).as_bytes());
        }
    }
    Ok(entries)
}

fn stage_entries(workdir: &Path, entries: &[u8], target: Target<'_>) -> Result<()> {
    if entries.is_empty() { return Ok(()); }
    let args: [&str; 4] = ["update-index", "--add", "-z", "--index-info"];
    check(&args, execute(workdir, &args, Some(entries), target)?)?;
    Ok(())
}

/// Side of a conflict, in the terms of Git.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

/// Resolves conflicts with one side; a side that deleted the file deletes it.
pub fn accept_side(workdir: &Path, side: Side, paths: &[String]) -> Result<()> {
    let (option, stage): (&str, &str) = match side {
        Side::Ours => ("--ours", "2"),
        Side::Theirs => ("--theirs", "3"),
    };
    let unmerged: Vec<u8> = read(workdir, &["ls-files", "--unmerged", "-z"])?;
    let unmerged: String = String::from_utf8_lossy(&unmerged).into_owned();
    // record: "<mode> <object> <stage>\t<path>"
    let kept: rustc_hash::FxHashSet<&str> = unmerged
        .split('\0')
        .filter_map(|record| record.split_once('\t'))
        .filter(|(entry, _)| entry.ends_with(stage))
        .map(|(_, path)| path)
        .collect();
    let (kept, deleted): (Vec<String>, Vec<String>) =
        paths.iter().cloned().partition(|path| kept.contains(path.as_str()));
    run_on_paths(workdir, &["checkout", option], &kept)?;
    run_on_paths(workdir, &["add"], &kept)?;
    run_on_paths(workdir, &["rm", "--quiet"], &deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_stay_out_of_the_logs() {
        assert_eq!(noted_command(&["stash", "push", "-m", "my idea", "--", "a b"]), "git stash push -m … -- \"a b\"");
        assert_eq!(noted_command(&["commit", "--message", "my idea"]), "git commit --message …");
        assert_eq!(noted_command(&["tag", "-a", "--message=my idea", "v1"]), "git tag -a --message=… v1");
        assert_eq!(noted_command(&["branch", "-m", "old", "new"]), "git branch -m old new");
    }
}
