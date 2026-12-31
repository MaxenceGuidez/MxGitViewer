use mx_git_viewer::git::cleanup::{self, Cleanup, Lost, Merged};
use mx_git_viewer::git::command;
use mx_git_viewer::git::refs::Refs;
use std::path::Path;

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
            &["config", "commit.gpgsign", "false"],
        ] {
            repository.git(args);
        }
        repository.commit("start");
        repository
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(self.path(), args).unwrap()
    }

    /// Each commit has a file of its own.
    fn commit(&self, name: &str) {
        std::fs::write(self.path().join(name), name).unwrap();
        self.git(&["add", "--all"]);
        self.git(&["commit", "-q", "-m", name]);
    }

    fn branch(&self, name: &str, commits: &[&str]) {
        self.git(&["checkout", "-q", "-b", name, "main"]);
        commits.iter().for_each(|commit| self.commit(commit));
        self.git(&["checkout", "-q", "main"]);
    }

    fn refs(&self) -> Refs {
        Refs::read(&gix::open(self.path()).unwrap()).unwrap()
    }

    fn merged(&self) -> Cleanup {
        cleanup::read_merged(self.path(), &self.refs()).unwrap()
    }

    fn lost(&self) -> Vec<Lost> {
        cleanup::read_lost(self.path(), &self.refs()).unwrap()
    }
}

#[test]
fn merged_branches_are_found_and_deleted() {
    let repository: Repository = Repository::new();
    repository.branch("feature/merged", &["a", "b"]);
    repository.branch("squashed", &["c", "d"]);
    repository.branch("early", &[]);
    repository.branch("open", &["e"]);
    repository.branch("elsewhere", &["f"]);
    repository.git(&["merge", "-q", "--no-ff", "feature/merged"]);
    repository.git(&["merge", "-q", "--no-ff", "elsewhere"]);
    repository.git(&["merge", "-q", "--squash", "squashed"]);
    repository.git(&["commit", "-q", "-m", "squashed"]);
    repository.branch("fresh", &[]);
    let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
    repository.git(&["worktree", "add", "-q", &folder.path().join("other").to_string_lossy(), "elsewhere"]);

    let Cleanup { main, merged }: Cleanup = repository.merged();
    let mut found: Vec<(&str, bool, bool)> =
        merged.iter().map(|branch| (branch.name.as_str(), branch.is_squashed, branch.is_new)).collect();
    found.sort();
    assert_eq!(main, "main");
    assert_eq!(found, [("early", false, false), ("feature/merged", false, false), ("fresh", false, true), ("squashed", true, false)]);

    let chosen: Vec<Merged> = merged.into_iter().filter(|branch| !branch.is_new).collect();
    let late: Vec<Merged> = chosen.iter().map(|branch| Merged { id: repository.refs().head_target().unwrap(), ..branch.clone() }).collect();
    assert!(cleanup::delete(repository.path(), &late).is_err());
    assert_eq!(repository.merged().merged.len(), 4);
    cleanup::delete(repository.path(), &chosen).unwrap();
    assert_eq!(repository.merged().merged.len(), 1);
}

#[test]
fn lost_commits_come_back() {
    let repository: Repository = Repository::new();
    assert_eq!(repository.lost(), []);
    repository.branch("deleted", &["a", "b"]);
    repository.git(&["branch", "-D", "deleted"]);
    repository.branch("merged", &["c"]);
    repository.git(&["merge", "-q", "--no-ff", "merged"]);
    repository.git(&["branch", "-d", "merged"]);
    repository.branch("old", &["d"]);
    repository.git(&["branch", "-m", "old", "new"]);
    repository.commit("lost");
    repository.git(&["reset", "-q", "--hard", "HEAD~1"]);
    repository.git(&["checkout", "-q", "--detach"]);
    repository.git(&["checkout", "-q", "main"]);

    let mut lost: Vec<(Option<String>, String, usize)> =
        repository.lost().into_iter().map(|lost| (lost.branch, lost.subject, lost.count)).collect();
    lost.sort();
    let expected: [(Option<String>, String, usize); 3] = [
        (None, "lost".into(), 1),
        (Some("deleted".into()), "b".into(), 2),
        (Some("merged".into()), "c".into(), 0),
    ];
    let without_renamed: Vec<_> = lost.into_iter().filter(|(name, ..)| name.as_deref() != Some("old")).collect();
    assert_eq!(without_renamed, expected);

    let deleted: Lost = repository.lost().into_iter().find(|lost| lost.branch.as_deref() == Some("deleted")).unwrap();
    cleanup::restore(repository.path(), "deleted", &deleted.id).unwrap();
    assert_eq!(repository.git(&["log", "-1", "--format=%s", "deleted"]), "b");
    assert!(repository.lost().iter().all(|lost| lost.branch.as_deref() != Some("deleted")));
}
