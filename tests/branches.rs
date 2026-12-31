use mx_git_viewer::git::command;
use mx_git_viewer::git::compare::{self, Comparison, Place};
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::git::rewrite::{self, Outcome};
use mx_git_viewer::git::{ObjectId, squash, worktrees};
use std::path::{Path, PathBuf};

struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    /// `main` and `topic` have the commit "start" in common, then each one has its own.
    fn new() -> Self {
        let repository: Self = Self { root: tempfile::Builder::new().prefix("a repo ").tempdir().unwrap() };
        std::fs::create_dir(repository.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "core.autocrlf", "false"],
            &["config", "commit.gpgsign", "false"],
        ] {
            repository.git(args);
        }
        repository.commit("start", "shared.txt", "shared\n");
        repository.git(&["checkout", "-q", "-b", "topic"]);
        repository.commit("first", "a.txt", "a\n");
        repository.commit("second", "b.txt", "b\n");
        repository.git(&["checkout", "-q", "main"]);
        repository.commit("other", "main.txt", "main\n");
        repository
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("shop")
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(&self.path(), args).unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path().join(name), text).unwrap();
    }

    fn commit(&self, message: &str, name: &str, text: &str) {
        self.write(name, text);
        self.git(&["add", name]);
        self.git(&["commit", "-q", "-m", message]);
    }

    fn id(&self, revision: &str) -> ObjectId {
        ObjectId::from_hex(self.git(&["rev-parse", revision]).as_bytes()).unwrap()
    }

    fn squash(&self, message: &str) -> anyhow::Result<Outcome> {
        squash::merge(&self.path(), &self.path().join(".git"), "topic", message)
    }

    fn compare(&self, from: &str, to: &str) -> anyhow::Result<Comparison> {
        let place = |name: &str| Place { name: name.to_owned(), id: self.id(name) };
        compare::read(&gix::open(self.path()).unwrap(), &self.path(), place(from), place(to))
    }

    fn refs(&self) -> Refs {
        Refs::read(&gix::open(self.path()).unwrap()).unwrap()
    }
}

#[test]
fn a_branch_becomes_a_single_commit() {
    let repository: Repository = Repository::new();
    let before: ObjectId = repository.id("HEAD");
    assert_eq!(squash::suggested_message(&repository.path(), "topic").unwrap(), "topic\n\n* first\n* second");
    // neither of them goes in the commit
    repository.write("staged.txt", "staged");
    repository.git(&["add", "staged.txt"]);
    repository.write("main.txt", "not committed");
    assert_eq!(repository.squash("Topic\n\n# not a comment").unwrap(), Outcome::Done);
    assert_eq!(repository.git(&["log", "-1", "--format=%B"]), "Topic\n\n# not a comment");
    assert_eq!(repository.git(&["log", "-1", "--format=%P"]), before.to_string());
    assert_eq!(repository.git(&["show", "--format=", "--name-only", "HEAD"]), "a.txt\nb.txt");
    assert_eq!(repository.git(&["status", "--porcelain"]), "M main.txt\nA  staged.txt");
    let head: ObjectId = repository.id("HEAD");
    rewrite::restore(&repository.path(), &repository.path().join(".git"), head).unwrap();
    assert_eq!(repository.id("HEAD"), before);
    // git only forgets that it was staged
    assert_eq!(repository.git(&["status", "--porcelain"]), "M main.txt\n?? staged.txt");
}

#[test]
fn the_only_commit_of_a_branch_gives_its_message() {
    let repository: Repository = Repository::new();
    repository.git(&["branch", "-f", "topic", "topic~1"]);
    assert_eq!(squash::suggested_message(&repository.path(), "topic").unwrap(), "first");
}

#[test]
fn a_squash_that_conflicts_changes_nothing() {
    let repository: Repository = Repository::new();
    repository.commit("same file", "a.txt", "something else\n");
    let before: ObjectId = repository.id("HEAD");
    let error: String = format!("{:#}", repository.squash("Topic").unwrap_err());
    assert!(error.starts_with("Both branches changed the same lines") && error.ends_with("a.txt"), "{error}");
    assert_eq!(repository.id("HEAD"), before);
    assert_eq!(repository.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_squash_brings_something() {
    let repository: Repository = Repository::new();
    repository.squash("Topic").unwrap();
    assert!(repository.squash("Again").is_err());
    assert_eq!(repository.git(&["log", "--reverse", "--format=%s"]), "start\nother\nTopic");
}

#[test]
fn a_squash_never_writes_over_local_changes() {
    let repository: Repository = Repository::new();
    let before: ObjectId = repository.id("HEAD");
    repository.write("a.txt", "mine");
    assert!(repository.squash("Topic").is_err());
    assert_eq!(repository.id("HEAD"), before);
    assert_eq!(std::fs::read_to_string(repository.path().join("a.txt")).unwrap(), "mine");
}

#[test]
fn the_hook_of_messages_has_its_say() {
    let repository: Repository = Repository::new();
    let hook: PathBuf = repository.path().join(".git/hooks/commit-msg");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\ngrep -q '^feat' \"$1\" || { echo 'no type' >&2; exit 1; }\necho checked >> \"$1\"\n").unwrap();
    let error: String = format!("{:#}", repository.squash("Topic").unwrap_err());
    assert!(error.contains("no type"), "{error}");
    repository.squash("feat: topic\n\n").unwrap();
    assert_eq!(repository.git(&["log", "-1", "--format=%B"]), "feat: topic\n\nchecked");
}

#[test]
fn two_branches_are_compared_from_where_they_parted() {
    let repository: Repository = Repository::new();
    let comparison: Comparison = repository.compare("main", "topic").unwrap();
    let subjects = |own: &compare::Own| own.commits.iter().map(|(_, subject)| subject.clone()).collect::<Vec<String>>();
    assert_eq!((subjects(&comparison.only_from), comparison.only_from.count), (vec!["other".into()], 1));
    assert_eq!(subjects(&comparison.only_to), ["second", "first"]);
    assert_eq!(comparison.base, repository.id("main~1"));
    let paths: Vec<&str> = comparison.changes.iter().map(|change| change.path.as_str()).collect();
    assert_eq!(paths, ["a.txt", "b.txt"]);
}

#[test]
fn the_side_that_brings_something_is_looked_at() {
    let repository: Repository = Repository::new();
    repository.git(&["tag", "v1", "topic~1"]);
    let comparison: Comparison = repository.compare("topic", "v1").unwrap();
    assert_eq!((comparison.from.name.as_str(), comparison.to.name.as_str()), ("v1", "topic"));
    assert_eq!((comparison.only_from.count, comparison.only_to.count, comparison.changes.len()), (0, 1, 1));
    let same: Comparison = repository.compare("main", "main").unwrap();
    assert_eq!((same.only_from.count, same.only_to.count, same.changes.len()), (0, 0, 0));
}

#[test]
fn nothing_is_compared_without_a_common_commit() {
    let repository: Repository = Repository::new();
    repository.git(&["checkout", "-q", "--orphan", "alone"]);
    repository.git(&["commit", "-q", "-m", "alone"]);
    assert!(repository.compare("main", "alone").is_err());
}

#[test]
fn worktrees_are_added_listed_and_removed() {
    let repository: Repository = Repository::new();
    let (path, git_dir): (PathBuf, PathBuf) = (repository.path(), repository.path().join(".git"));
    assert_eq!(worktrees::read(&path, &git_dir), []);
    let folder: PathBuf = worktrees::suggested_path(&path, "feature/été");
    assert_eq!(folder.file_name().unwrap(), "shop-feature-été");
    repository.git(&["branch", "feature/été"]);
    let refs: Refs = repository.refs();
    worktrees::add(&path, &refs, RefKind::Local, "feature/été", &folder).unwrap();
    assert!(folder.join("shared.txt").exists());
    let found = worktrees::read(&path, &git_dir);
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].is_main, found[0].is_current, found[0].branch.as_deref()), (true, true, Some("main")));
    assert_eq!((found[1].is_main, found[1].is_current, found[1].branch.as_deref()), (false, false, Some("feature/été")));
    assert_eq!(found[1].path.file_name(), folder.file_name());
    let other = worktrees::read(&folder, &git_dir);
    assert_eq!((other[0].is_current, other[1].is_current), (false, true));
    // a branch only goes in one of them, and a folder with files is left alone
    assert!(worktrees::add(&path, &refs, RefKind::Local, "feature/été", &path.with_file_name("again")).is_err());
    assert!(worktrees::add(&path, &refs, RefKind::Local, "topic", &folder).is_err());
    std::fs::write(folder.join("new.txt"), "not committed").unwrap();
    assert!(worktrees::remove(&path, &folder).is_err());
    std::fs::remove_file(folder.join("new.txt")).unwrap();
    worktrees::remove(&path, &folder).unwrap();
    assert!(!folder.exists());
    assert_eq!(worktrees::read(&path, &git_dir), []);
}

#[test]
fn a_worktree_that_was_deleted_by_hand_can_be_forgotten() {
    let repository: Repository = Repository::new();
    let folder: PathBuf = worktrees::suggested_path(&repository.path(), "topic");
    worktrees::add(&repository.path(), &repository.refs(), RefKind::Local, "topic", &folder).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let found = worktrees::read(&repository.path(), &repository.path().join(".git"));
    assert!(found[1].is_missing);
    worktrees::remove(&repository.path(), &found[1].path).unwrap();
    assert_eq!(worktrees::read(&repository.path(), &repository.path().join(".git")), []);
}

#[test]
fn a_branch_of_a_server_gets_its_local_one_in_a_worktree() {
    let repository: Repository = Repository::new();
    let copy: PathBuf = repository.path().with_file_name("copy");
    let source: String = repository.path().to_string_lossy().into_owned();
    command::run(repository.root.path(), &["clone", "-q", &source, &copy.to_string_lossy()]).unwrap();
    let refs: Refs = Refs::read(&gix::open(&copy).unwrap()).unwrap();
    let folder: PathBuf = worktrees::suggested_path(&copy, "topic");
    worktrees::add(&copy, &refs, RefKind::Remote, "origin/topic", &folder).unwrap();
    let run = |args: &[&str]| command::run(Path::new(&folder), args).unwrap();
    assert_eq!(run(&["rev-parse", "--abbrev-ref", "HEAD"]), "topic");
    assert_eq!(run(&["rev-parse", "--abbrev-ref", "topic@{upstream}"]), "origin/topic");
}
