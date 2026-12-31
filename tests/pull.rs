use mx_git_viewer::git::command;
use mx_git_viewer::git::pull::pull;
use mx_git_viewer::settings::PullMode;
use std::path::{Path, PathBuf};

/// Repository that has a commit of its own, as its server does.
struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    fn new() -> Self {
        let repository: Self = Self { root: tempfile::tempdir().unwrap() };
        let (other, mine): (PathBuf, PathBuf) = (repository.root.path().join("other"), repository.mine());
        command::run(repository.root.path(), &["init", "-q", "--bare", "-b", "main", "server"]).unwrap();
        for folder in ["other", "mine"] {
            command::run(repository.root.path(), &["clone", "-q", "server", folder]).unwrap();
            for args in [
                &["config", "user.name", "Test"][..],
                &["config", "user.email", "test@example.com"],
                &["config", "commit.gpgsign", "false"],
                &["config", "core.autocrlf", "false"],
                &["checkout", "-q", "-B", "main"],
            ] {
                command::run(&repository.root.path().join(folder), args).unwrap();
            }
        }
        commit(&other, "start");
        command::run(&other, &["push", "-q", "-u", "origin", "main"]).unwrap();
        command::run(&mine, &["pull", "-q", "origin", "main"]).unwrap();
        command::run(&mine, &["branch", "-q", "-u", "origin/main"]).unwrap();
        commit(&other, "theirs");
        command::run(&other, &["push", "-q"]).unwrap();
        commit(&mine, "mine");
        repository
    }

    fn mine(&self) -> PathBuf {
        self.root.path().join("mine")
    }

    /// Subjects without the merge, and how many merges there are.
    fn log(&self) -> (Vec<String>, usize) {
        let subjects: String = command::run(&self.mine(), &["log", "--no-merges", "--topo-order", "--format=%s"]).unwrap();
        let merges: String = command::run(&self.mine(), &["rev-list", "--count", "--merges", "HEAD"]).unwrap();
        (subjects.lines().map(str::to_owned).collect(), merges.trim().parse().unwrap())
    }
}

fn commit(folder: &Path, name: &str) {
    std::fs::write(folder.join(name), name).unwrap();
    command::run(folder, &["add", name]).unwrap();
    command::run(folder, &["commit", "-q", "-m", name]).unwrap();
}

#[test]
fn joins_both_sides_with_a_merge() {
    let repository: Repository = Repository::new();
    pull(&repository.mine(), PullMode::Merge).unwrap();
    assert_eq!(repository.log().1, 1);
    assert!(repository.mine().join("theirs").exists() && repository.mine().join("mine").exists());
}

#[test]
fn puts_the_commits_made_here_on_top_with_a_rebase() {
    let repository: Repository = Repository::new();
    // what is not committed neither stops it nor goes away
    std::fs::write(repository.mine().join("start"), "changed").unwrap();
    pull(&repository.mine(), PullMode::Rebase).unwrap();
    assert_eq!(repository.log(), (vec!["mine".to_owned(), "theirs".to_owned(), "start".to_owned()], 0));
    assert_eq!(std::fs::read_to_string(repository.mine().join("start")).unwrap(), "changed");
}

#[test]
fn follows_the_settings_of_git() {
    let repository: Repository = Repository::new();
    command::run(&repository.mine(), &["config", "pull.rebase", "true"]).unwrap();
    pull(&repository.mine(), PullMode::Git).unwrap();
    assert_eq!(repository.log().1, 0);

    // without any, Git alone would refuse to choose
    let repository: Repository = Repository::new();
    pull(&repository.mine(), PullMode::Git).unwrap();
    assert!(repository.mine().join("theirs").exists());
}
