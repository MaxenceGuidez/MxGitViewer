use super::diff::{self, RowSelection};
use super::status::FileChange;
use anyhow::{Context as _, Result, bail};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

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

/// What a command may write to.
#[derive(Clone, Copy)]
enum Target<'a> {
    Nothing,
    Repository,
    /// The repository, with another file in place of its index.
    Index(&'a Path),
}

fn execute(workdir: &Path, args: &[&str], input: Option<&[u8]>, target: Target<'_>) -> Result<Output> {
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
    let mut child: std::process::Child = command.spawn().context("Cannot start git. Is it installed and in PATH?")?;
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

fn check(args: &[&str], output: Output) -> Result<Vec<u8>> {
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
            return Ok(false);
        }
        line.clear();
    }
    let status: std::process::ExitStatus = child.wait()?;
    check(args, Output { status, stdout: Vec::new(), stderr: errors.join().unwrap_or_default() })?;
    Ok(true)
}

/// Runs a command that changes the repository.
pub fn run(workdir: &Path, args: &[&str]) -> Result<String> {
    let output: Vec<u8> = check(args, execute(workdir, args, None, Target::Repository)?)?;
    Ok(String::from_utf8_lossy(&output).trim().to_owned())
}

/// Runs an interactive rebase. `editor` is the shell command that writes the list of its steps.
pub(super) fn run_with_todo(workdir: &Path, args: &[&str], editor: &str) -> Result<Output> {
    let mut command: Command = command(workdir);
    command.args(args).stdin(Stdio::null()).env("GIT_SEQUENCE_EDITOR", editor);
    command.output().context("Cannot start git. Is it installed and in PATH?")
}

/// Looks at the remotes without ever asking the user for anything.
pub fn fetch_quietly(workdir: &Path) -> Result<()> {
    let args: [&str; 14] = [
        "-c", "core.askPass=",
        "-c", "credential.interactive=false",
        // a dead connection must not keep the next commands waiting
        "-c", "http.lowSpeedLimit=1000",
        "-c", "http.lowSpeedTime=15",
        "fetch", "--all", "--quiet", "--no-write-fetch-head", "--no-auto-maintenance", "--no-recurse-submodules",
    ];
    let mut command: Command = command(workdir);
    command.args(args).stdin(Stdio::null()).env("GCM_INTERACTIVE", "never").env("SSH_ASKPASS_REQUIRE", "never");
    let output: Output = command.output().context("Cannot start git. Is it installed and in PATH?")?;
    check(&["fetch"], output).map(drop)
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
        let index: String = String::from_utf8_lossy(&read(workdir, &["rev-parse", "--git-path", "index"])?).trim().to_owned();
        let index: PathBuf = workdir.join(index);
        if index.exists() {
            // keeps file times, git would hash the whole tree again without them
            std::fs::copy(index, &copy)?;
        }
        // -i: the working tree has no say in this
        let reset: [&str; 4] = ["read-tree", "--reset", "-i", "HEAD"];
        check(&reset, execute(workdir, &reset, None, target)?)?;
    }
    write_paths(workdir, &["add", "--all"], &request.paths, target)?;
    write_paths(workdir, &["rm", "--cached", "--quiet", "--force", "--ignore-unmatch"], &request.unfollowed, target)?;
    stage_entries(workdir, partial, target)?;
    check(args, execute(workdir, args, None, target)?)?;

    let mut committed: Vec<String> = [request.paths.as_slice(), &request.unfollowed].concat();
    committed.extend(request.partial.iter().flat_map(|(change, _)| change.all_paths()).cloned());
    run_on_paths(workdir, &["reset", "--quiet"], &committed)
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
