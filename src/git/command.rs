use anyhow::{Context as _, Result, bail};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn command(workdir: &Path) -> Command {
    let mut command: Command = Command::new("git");
    command
        .current_dir(workdir)
        // never block on a console prompt nobody can see
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env("LC_ALL", "C.UTF-8");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn execute(workdir: &Path, args: &[&str], input: Option<&[u8]>, read_only: bool) -> Result<Output> {
    let mut command: Command = command(workdir);
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if read_only {
        command.env("GIT_OPTIONAL_LOCKS", "0");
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
    check(args, execute(workdir, args, None, true)?)
}

/// Runs a command that changes the repository.
pub fn run(workdir: &Path, args: &[&str]) -> Result<String> {
    let output: Vec<u8> = check(args, execute(workdir, args, None, false)?)?;
    Ok(String::from_utf8_lossy(&output).trim().to_owned())
}

/// Same as [`run`], feeding NUL-separated paths through stdin.
///
/// Avoids the Windows command line length limit on large selections.
pub fn run_on_paths(workdir: &Path, args: &[&str], paths: &[String]) -> Result<()> {
    if paths.is_empty() { return Ok(()); }
    let mut full: Vec<&str> = vec!["--literal-pathspecs"];
    full.extend_from_slice(args);
    full.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    check(args, execute(workdir, &full, Some(paths.join("\0").as_bytes()), false)?)?;
    Ok(())
}

pub struct CommitRequest<'a> {
    pub message: &'a str,
    pub amend: bool,
    /// Every path to commit, both sides of a rename included.
    pub paths: Vec<String>,
    pub untracked: Vec<String>,
    pub merging: bool,
}

pub fn commit(workdir: &Path, request: &CommitRequest<'_>) -> Result<()> {
    run_on_paths(workdir, &["add"], &request.untracked)?;
    let mut message: tempfile::NamedTempFile = tempfile::NamedTempFile::new()?;
    message.write_all(request.message.as_bytes())?;
    message.flush()?;
    let message_path: String = message.path().to_string_lossy().into_owned();
    let mut args: Vec<&str> = vec!["commit", "--quiet", "-F", &message_path];
    if request.amend {
        args.push("--amend");
    }
    if request.merging {
        // git refuses partial commits while a merge is in progress
        run_on_paths(workdir, &["add", "--all"], &request.paths)?;
        run(workdir, &args)?;
        return Ok(());
    }
    args.push("--only");
    if request.paths.is_empty() {
        run(workdir, &args)?;
        return Ok(());
    }
    run_on_paths(workdir, &args, &request.paths)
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
