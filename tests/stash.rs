use mx_git_viewer::git::command;
use mx_git_viewer::git::details::CommitDetails;
use mx_git_viewer::git::stash::{self, Stash};
use mx_git_viewer::git::status::{self, ChangeKind, FileChange};
use std::path::{Path, PathBuf};

struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    fn new() -> Self {
        let repository: Self = Self { root: tempfile::Builder::new().prefix("a repo ").tempdir().unwrap() };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "core.autocrlf", "false"],
            &["config", "commit.gpgsign", "false"],
        ] {
            repository.git(args);
        }
        for (name, text) in [("a", "one\n"), ("staged", "one\n"), ("old name", "moved\nwithout\nany\nchange\n"), ("gone", "one\n"), ("left", "one\n")] {
            repository.write(name, text);
        }
        repository.git(&["add", "--all"]);
        repository.git(&["commit", "-q", "-m", "start"]);
        // a bit of everything
        repository.write("a", "one\ntwo\n");
        repository.write("staged", "one\ntwo\n");
        repository.write("added", "new\n");
        repository.git(&["add", "staged", "added"]);
        repository.git(&["mv", "old name", "new name"]);
        std::fs::remove_file(repository.path().join("gone")).unwrap();
        repository.git(&["rm", "-q", "--cached", "left"]);
        std::fs::create_dir_all(repository.path().join("folder/inside")).unwrap();
        repository.write("folder/inside/[new]", "new\n");
        repository.write("other", "new\n");
        repository
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(self.path(), args).unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path().join(name), text).unwrap();
    }

    fn changes(&self) -> Vec<FileChange> {
        status::read(self.path(), &self.path().join(".git")).unwrap().changes
    }

    fn paths(&self) -> Vec<String> {
        self.changes().into_iter().map(|change| change.path).collect()
    }

    fn stash(&self, names: &[&str], message: &str) {
        let changes: Vec<FileChange> =
            self.changes().into_iter().filter(|change| names.contains(&change.path.as_str())).collect();
        assert_eq!(changes.len(), names.len());
        stash::push(self.path(), &changes, message).unwrap();
    }

    fn stashes(&self) -> Vec<Stash> {
        let git_dir: PathBuf = self.path().join(".git");
        stash::read_all(self.path(), &git_dir)
    }

    fn details(&self) -> CommitDetails {
        stash::details(&gix::open(self.path()).unwrap(), self.stashes()[0].id).unwrap()
    }
}

#[test]
fn only_the_chosen_files_are_put_aside() {
    let repository: Repository = Repository::new();
    let before: String = repository.git(&["status", "--porcelain", "--untracked-files=all"]);
    let chosen: [&str; 5] = ["a", "added", "folder/inside/[new]", "gone", "new name"];
    repository.stash(&chosen, "my work");
    assert_eq!(repository.paths(), ["left", "other", "staged"]);
    assert_eq!(repository.git(&["diff", "--cached", "--name-only"]), "left\nstaged");
    assert!(!repository.path().join("folder").exists());

    assert_eq!(repository.stashes()[0].message, "On main: my work");
    let details: CommitDetails = repository.details();
    let files: Vec<(&str, ChangeKind)> =
        details.changes.iter().map(|change| (change.path.as_str(), change.kind)).collect();
    let kinds: [ChangeKind; 5] =
        [ChangeKind::Modified, ChangeKind::Added, ChangeKind::Untracked, ChangeKind::Deleted, ChangeKind::Renamed];
    assert_eq!(files, chosen.into_iter().zip(kinds).collect::<Vec<(&str, ChangeKind)>>());
    assert_eq!(details.parents.len(), 1);
    assert!(details.stash.unwrap().new_files.is_some());

    // Git takes it for its own: nothing is lost on the way back
    let staged: String = repository.git(&["commit", "-q", "-m", "the rest"]);
    assert!(staged.is_empty());
    repository.git(&["stash", "pop", "--quiet"]);
    assert!(repository.stashes().is_empty());
    let after: String = repository.git(&["status", "--porcelain", "--untracked-files=all"]);
    for path in ["a", "added", "folder/inside/[new]", "gone", "new name"] {
        assert!(before.contains(path) && after.contains(path), "{path} is missing in:\n{after}");
    }
    assert_eq!(std::fs::read_to_string(repository.path().join("a")).unwrap(), "one\ntwo\n");
}

#[test]
fn a_file_that_git_stops_following_stays_on_the_disk() {
    let repository: Repository = Repository::new();
    repository.write("left", "edited\n");
    repository.write(".git/info/exclude", "left\n");
    repository.stash(&["left"], "");
    assert!(repository.stashes()[0].message.starts_with("WIP on main: "));
    assert_eq!(std::fs::read_to_string(repository.path().join("left")).unwrap(), "edited\n");
    assert_eq!(repository.details().changes[0].kind, ChangeKind::Deleted);
}

#[test]
fn everything_can_be_put_aside() {
    let repository: Repository = Repository::new();
    repository.write("left", "edited\n");
    let paths: Vec<String> = repository.paths();
    stash::push(repository.path(), &repository.changes(), "all").unwrap();
    assert!(repository.changes().is_empty());
    repository.git(&["stash", "pop", "--quiet"]);
    assert_eq!(repository.paths().len(), paths.len() + 1, "the rename is back in two pieces");
    assert_eq!(std::fs::read_to_string(repository.path().join("left")).unwrap(), "edited\n");
}

#[test]
fn a_file_goes_back_to_a_version() {
    let repository: Repository = Repository::new();
    let head: gix::ObjectId = gix::ObjectId::from_hex(repository.git(&["rev-parse", "HEAD"]).as_bytes()).unwrap();
    assert!(!command::is_committed(repository.path(), "a").unwrap());
    command::restore_version(repository.path(), &head, "a").unwrap();
    assert!(command::is_committed(repository.path(), "a").unwrap());
    // it is not in the index anymore, nor on the disk
    command::restore_version(repository.path(), &head, "old name").unwrap();
    assert!(repository.path().join("old name").exists());
    assert!(!command::is_committed(repository.path(), "other").unwrap());
}
