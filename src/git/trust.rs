//! Finds what a repository would start by itself: programs named in its own configuration, and its hooks.
//!
//! None of it comes with a clone. It is there when a whole folder was given, in an archive or on a shared drive.

use gix::config::Source;
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Repositories that the user trusts, along with the ones cloned here.
static TRUSTED: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// Deepest submodule that is looked into.
const MAX_DEPTH: usize = 8;

const HOOKS: [&str; 17] = [
    "applypatch-msg", "commit-msg", "fsmonitor-watchman", "post-applypatch", "post-checkout", "post-commit",
    "post-index-change", "post-merge", "post-rewrite", "pre-applypatch", "pre-auto-gc", "pre-commit", "pre-merge-commit",
    "pre-push", "pre-rebase", "prepare-commit-msg", "reference-transaction",
];

/// What Git LFS writes in the configuration of a repository.
const LFS_FILTERS: [&str; 5] = [
    "git-lfs clean -- %f", "git-lfs smudge -- %f", "git-lfs smudge --skip -- %f", "git-lfs filter-process",
    "git-lfs filter-process --skip",
];

/// Something that starts a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Threat {
    /// Setting or hook.
    pub name: String,
    pub program: String,
}

/// The repository was not opened: nothing of it has run.
#[derive(Clone, Debug)]
pub struct Untrusted {
    pub workdir: PathBuf,
    pub threats: Vec<Threat>,
}

impl fmt::Display for Untrusted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} can start programs, and is not trusted", self.workdir.display())?;
        self.threats.iter().try_for_each(|threat| write!(formatter, "\n{}: {}", threat.name, threat.program))
    }
}

impl std::error::Error for Untrusted {}

fn trusted() -> MutexGuard<'static, HashSet<PathBuf>> {
    TRUSTED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn trust(repositories: impl IntoIterator<Item = PathBuf>) {
    trusted().extend(repositories);
}

pub fn is_trusted(workdir: &Path) -> bool {
    trusted().contains(workdir)
}

/// Whether the user trusts the repository, or the one that this folder is a worktree of: both have the same settings and hooks.
pub fn is_trusted_in(workdir: &Path, git_dir: &Path, common_dir: &Path) -> bool {
    if is_trusted(workdir) { return true; }
    // anything can be written in the folder itself, not in the repository that is trusted
    if git_dir.parent() != Some(common_dir.join("worktrees").as_path()) { return false; }
    common_dir.parent().is_some_and(is_trusted)
}

/// What Git would start in this repository and in its submodules, that the user did not ask for.
pub fn threats(repository: &gix::Repository) -> Vec<Threat> {
    let mut found: Vec<Threat> = Vec::new();
    collect(repository, "", 0, &mut found);
    found
}

fn collect(repository: &gix::Repository, place: &str, depth: usize, found: &mut Vec<Threat>) {
    let mut add = |name: String, program: String| {
        let name: String = if place.is_empty() { name } else { format!("{place}: {name}") };
        found.push(Threat { name, program });
    };
    let configuration = repository.config_snapshot();
    for section in configuration.plumbing().sections() {
        if !matches!(section.meta().source, Source::Local | Source::Worktree) { continue; }
        let group: String = section.header().name().to_string().to_lowercase();
        let part: String = section.header().subsection_name().map(ToString::to_string).unwrap_or_default();
        let names: HashSet<String> = section.value_names().map(|name| name.to_lowercase()).collect();
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        for name in names {
            for value in section.values(&name) {
                let value: String = value.to_string();
                if !starts_program(&group, &part, &name, &value) { continue; }
                let middle: String = if part.is_empty() { String::new() } else { format!("{part}.") };
                add(format!("{group}.{middle}{name}"), value);
            }
        }
    }
    for hook in hooks_of(&repository.common_dir().join("hooks")) {
        let name: String = hook.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        add(name, hook.to_string_lossy().into_owned());
    }
    if depth == MAX_DEPTH { return; }
    // git status also runs in the submodules, whatever .gitmodules tells
    let (Some(workdir), Ok(index)) = (repository.workdir(), repository.index()) else { return };
    for entry in index.entries() {
        if entry.mode != gix::index::entry::Mode::COMMIT { continue; }
        let path: String = entry.path(&index).to_string();
        let Ok(module) = gix::open(workdir.join(&path)) else { continue };
        let place: String = if place.is_empty() { path } else { format!("{place}/{path}") };
        collect(&module, &place, depth + 1, found);
    }
}

/// All of it in lowercase, but the value.
fn starts_program(group: &str, part: &str, name: &str, value: &str) -> bool {
    let value: &str = value.trim();
    if value.is_empty() { return false; }
    let runs = |address: &str| address.trim_start().to_lowercase().starts_with("ext::");
    if runs(value) || runs(part) { return true; }
    match (group, name) {
        ("core", "fsmonitor") => {
            !["true", "false", "yes", "no", "on", "off", "0", "1"].contains(&value.to_lowercase().as_str())
        }
        ("core", "sshcommand" | "gitproxy" | "askpass" | "hookspath" | "alternaterefscommand") => true,
        ("credential", "helper") => !is_plain_helper(value),
        ("filter", "clean" | "smudge" | "process") => !LFS_FILTERS.contains(&value),
        ("diff", "external" | "command" | "textconv") | ("merge", "driver") | ("hook", "command") => true,
        ("remote", "uploadpack" | "receivepack" | "vcs") => true,
        ("gpg", "program" | "defaultkeycommand") | ("trailer", "command" | "cmd") => true,
        ("submodule", "update") => value.starts_with('!'),
        _ => false,
    }
}

/// `manager` or `store --file=…` start a helper of Git. Anything else goes through a shell.
fn is_plain_helper(value: &str) -> bool {
    let is_word = |character: char| character.is_ascii_alphanumeric() || "-_".contains(character);
    let is_plain = |character: char| is_word(character) || " .=:/\\~,".contains(character);
    let program: &str = value.split(' ').next().unwrap_or_default();
    program.chars().all(is_word) && value.chars().all(is_plain)
}

fn hooks_of(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Vec::new() };
    let mut hooks: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let is_sample: bool = path.extension().is_some_and(|extension| extension == "sample");
            let is_hook: bool = path.file_stem().is_some_and(|name| HOOKS.iter().any(|hook| name == *hook));
            is_hook && !is_sample && path.is_file() && !is_from_lfs(path)
        })
        .collect();
    hooks.sort();
    hooks
}

/// Git LFS writes the same hooks everywhere, which only call it.
fn is_from_lfs(hook: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(hook) else { return false };
    let name: std::borrow::Cow<'_, str> = hook.file_stem().unwrap_or_default().to_string_lossy();
    let call: String = format!("git lfs {name} \"$@\"");
    let mut has_call: bool = false;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        if line == call {
            has_call = true;
            continue;
        }
        let Some(rest) = line.strip_prefix("command -v git-lfs >/dev/null 2>&1 || { ") else { return false };
        let Some(rest) = rest.strip_prefix("echo >&2 ").or_else(|| rest.strip_prefix("printf >&2 ")) else { return false };
        let Some(messages) = rest.strip_suffix("; exit 2; }") else { return false };
        // only texts in quotes, without anything that the shell would run
        let is_text = |(index, part): (usize, &str)| match index % 2 {
            0 => part.trim().is_empty(),
            _ => !part.contains(['`', '$']),
        };
        if !messages.split('"').enumerate().all(is_text) { return false; }
    }
    has_call
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    fn names(threats: &[Threat]) -> Vec<&str> {
        threats.iter().map(|threat| threat.name.as_str()).collect()
    }

    #[test]
    fn only_what_starts_a_program_is_a_threat() {
        let is = |key: &str, value: &str| {
            let (group, rest) = key.split_once('.').unwrap();
            let (part, name) = rest.rsplit_once('.').unwrap_or(("", rest));
            starts_program(group, part, name, value)
        };
        let harmless: [(&str, &str); 14] = [
            ("core.fsmonitor", "true"), ("core.fsmonitor", ""), ("core.autocrlf", "true"), ("user.name", "calc.exe"),
            ("credential.helper", "manager"), ("credential.helper", "store --file=C:/a/b"), ("credential.helper", "wincred"),
            ("filter.lfs.clean", "git-lfs clean -- %f"), ("filter.lfs.process", "git-lfs filter-process"),
            ("remote.origin.url", "https://example.com/a.git"), ("submodule.a.update", "rebase"), ("commit.gpgsign", "true"),
            ("branch.main.remote", "origin"), ("filter.lfs.required", "true"),
        ];
        for (key, value) in harmless {
            assert!(!is(key, value), "{key} = {value}");
        }
        let threats: [(&str, &str); 15] = [
            ("core.fsmonitor", "./a.sh"), ("core.sshcommand", "calc"), ("core.hookspath", ".husky"), ("credential.helper", "!calc"),
            ("credential.helper", "store; calc"), ("credential.https://example.com.helper", "C:/a.exe"),
            ("credential.helper", "$(calc)"), ("filter.lfs.clean", "git-lfs clean -- %f; calc"), ("filter.a.smudge", "calc"),
            ("diff.a.textconv", "calc"), ("remote.origin.url", "ext::sh -c calc"), ("url.ext::sh -c calc.insteadof", "https://"),
            ("submodule.a.update", "!calc"), ("gpg.program", "calc"), ("hook.a.command", "calc"),
        ];
        for (key, value) in threats {
            assert!(is(key, value), "{key} = {value}");
        }
    }

    #[test]
    fn threats_are_found_in_files_that_the_configuration_includes() -> Result<()> {
        let directory: tempfile::TempDir = tempfile::tempdir()?;
        let repository: gix::Repository = gix::init(directory.path())?;
        let git: PathBuf = repository.git_dir().to_owned();
        assert_eq!(threats(&gix::open(directory.path())?), []);
        let mut config: String = std::fs::read_to_string(git.join("config"))?;
        config.push_str("[include]\n\tpath = more\n");
        std::fs::write(git.join("config"), config)?;
        std::fs::write(git.join("more"), "[core]\n\tFSMonitor = ./probe.sh\n")?;
        std::fs::create_dir_all(git.join("hooks"))?;
        std::fs::write(git.join("hooks/pre-commit.sample"), "calc")?;
        std::fs::write(git.join("hooks/readme"), "calc")?;
        assert_eq!(names(&threats(&gix::open(directory.path())?)), ["core.fsmonitor"]);
        std::fs::write(git.join("hooks/post-checkout"), "calc")?;
        assert_eq!(names(&threats(&gix::open(directory.path())?)), ["core.fsmonitor", "post-checkout"]);
        Ok(())
    }

    #[test]
    fn hooks_of_git_lfs_are_known() -> Result<()> {
        let directory: tempfile::TempDir = tempfile::tempdir()?;
        let hook: PathBuf = directory.path().join("post-merge");
        let start: &str =
            "#!/bin/sh\ncommand -v git-lfs >/dev/null 2>&1 || { printf >&2 \"\\n%s\\n\" \"No git-lfs; 'sorry'.\"; exit 2; }\n";
        std::fs::write(&hook, format!("{start}git lfs post-merge \"$@\"\n"))?;
        assert!(is_from_lfs(&hook));
        for added in ["calc\n", "git lfs post-merge \"$@\"; calc\n"] {
            std::fs::write(&hook, format!("{start}git lfs post-merge \"$@\"\n{added}"))?;
            assert!(!is_from_lfs(&hook), "{added}");
        }
        for changed in ["$(calc)", "a\" calc \"b"] {
            std::fs::write(&hook, format!("{start}git lfs post-merge \"$@\"\n").replace("No git-lfs", changed))?;
            assert!(!is_from_lfs(&hook), "{changed}");
        }
        Ok(())
    }

    #[test]
    fn submodules_are_looked_into() -> Result<()> {
        let directory: tempfile::TempDir = tempfile::tempdir()?;
        let git = |place: &Path, args: &[&str]| crate::git::command::run(place, args);
        let inner: PathBuf = directory.path().join("sub");
        gix::init(directory.path())?;
        gix::init(&inner)?;
        git(&inner, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "--allow-empty", "-m", "a"])?;
        git(directory.path(), &["-c", "advice.addEmbeddedRepo=false", "add", "sub"])?;
        assert_eq!(threats(&gix::open(directory.path())?), []);
        git(&inner, &["config", "core.fsmonitor", "./probe.sh"])?;
        assert_eq!(names(&threats(&gix::open(directory.path())?)), ["sub: core.fsmonitor"]);
        Ok(())
    }
}
