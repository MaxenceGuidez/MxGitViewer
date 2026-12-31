use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::command::{self, CommitRequest};
use mx_git_viewer::git::log::{LogLoader, Scope, Snapshot};
use mx_git_viewer::git::rewrite::{self, Action, Backup, Outcome, Plan, Step};
use mx_git_viewer::git::status::{self, Operation};
use std::path::{Path, PathBuf};

struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    /// Commits named `one` to `four`, each one with its own file, in a folder whose name needs quotes.
    fn new() -> Self {
        let repository: Self = Self { root: tempfile::Builder::new().prefix("it's a repo ").tempdir().unwrap() };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "core.autocrlf", "false"],
            &["config", "commit.gpgsign", "false"],
        ] {
            repository.git(args);
        }
        for name in ["one", "two", "three", "four"] {
            repository.commit(name, &format!("{name}.txt"), name);
        }
        repository
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn git_dir(&self) -> PathBuf {
        self.path().join(".git")
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(self.path(), args).unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path().join(name), text).unwrap();
    }

    fn commit(&self, message: &str, name: &str, text: &str) {
        self.write(name, text);
        self.git(&["add", name]);
        self.git(&["commit", "-q", "-m", message]);
    }

    /// Subjects, oldest first.
    fn log(&self) -> Vec<String> {
        self.git(&["log", "--reverse", "--format=%s"]).lines().map(str::to_owned).collect()
    }

    fn head(&self) -> ObjectId {
        rewrite::head(self.path()).unwrap()
    }

    fn plan(&self, change: impl FnOnce(&mut Vec<Step>)) -> Plan {
        let line: Vec<ObjectId> = self
            .git(&["rev-list", "--reverse", "HEAD"])
            .lines()
            .map(|id| ObjectId::from_hex(id.as_bytes()).unwrap())
            .collect();
        let mut steps: Vec<Step> = rewrite::read_steps(self.path(), &line).unwrap();
        change(&mut steps);
        Plan { head: self.head(), line, steps, includes_pushed: false }
    }

    fn rewrite(&self, change: impl FnOnce(&mut Vec<Step>)) -> anyhow::Result<Outcome> {
        rewrite::rewrite(self.path(), &self.git_dir(), &self.plan(change))
    }

    fn backup(&self) -> Option<Backup> {
        rewrite::read_backups(&self.git_dir()).remove("main")
    }

    fn with_remote(self) -> (Self, tempfile::TempDir) {
        let remote: tempfile::TempDir = tempfile::tempdir().unwrap();
        self.git(&["init", "-q", "--bare", &remote.path().to_string_lossy()]);
        self.git(&["remote", "add", "origin", &remote.path().to_string_lossy()]);
        self.git(&["push", "-q", "-u", "origin", "main"]);
        (self, remote)
    }
}

#[test]
fn rewords_a_commit_and_leaves_the_rest() {
    let repository: Repository = Repository::new();
    let (first, before): (String, ObjectId) = (repository.git(&["rev-parse", "HEAD~3"]), repository.head());
    repository.write("one.txt", "not committed");
    // written like a comment, and in two parts
    let message: &str = "# été \"2\"\n\nBody of it's";
    assert_eq!(repository.rewrite(|steps| steps[1].message = message.into()).unwrap(), Outcome::Done);
    assert_eq!(repository.git(&["log", "-1", "--format=%B", "HEAD~2"]), message);
    assert_eq!(repository.log()[2..], ["three", "four"]);
    assert_eq!(repository.git(&["rev-parse", "HEAD~3"]), first);
    assert_eq!(std::fs::read_to_string(repository.path().join("one.txt")).unwrap(), "not committed");
    let backup: Backup = repository.backup().unwrap();
    assert_eq!((backup.before, backup.after), (before, Some(repository.head())));
}

#[test]
fn rewords_the_last_commit_without_what_is_staged() {
    let repository: Repository = Repository::new();
    repository.write("new.txt", "staged");
    repository.git(&["add", "new.txt"]);
    repository.rewrite(|steps| steps[3].message = "last".into()).unwrap();
    assert_eq!(repository.log(), ["one", "two", "three", "last"]);
    assert_eq!(repository.git(&["diff", "--cached", "--name-only"]), "new.txt");
}

#[test]
fn joins_drops_and_moves_commits() {
    let repository: Repository = Repository::new();
    repository
        .rewrite(|steps| {
            steps.swap(0, 1);
            steps[1].action = Action::Squash;
            steps[2].action = Action::Drop;
            steps[3].action = Action::Fixup;
        })
        .unwrap();
    assert_eq!(repository.git(&["log", "--format=%B"]), "two\n\none");
    assert_eq!(repository.git(&["ls-files"]), "four.txt\none.txt\ntwo.txt");
    assert!(!repository.path().join("three.txt").exists());
}

#[test]
fn drops_the_last_commits() {
    let repository: Repository = Repository::new();
    repository
        .rewrite(|steps| steps[2..].iter_mut().for_each(|step| step.action = Action::Drop))
        .unwrap();
    assert_eq!(repository.log(), ["one", "two"]);
}

#[test]
fn refuses_what_cannot_be_done() {
    let repository: Repository = Repository::new();
    let head: ObjectId = repository.head();
    assert!(repository.rewrite(|steps| steps[0].action = Action::Fixup).is_err());
    assert!(repository.rewrite(|steps| steps[2].message = " ".into()).is_err());
    assert_eq!(repository.rewrite(|_| ()).unwrap(), Outcome::Done);
    let mut late: Plan = repository.plan(|steps| steps[3].action = Action::Drop);
    late.head = late.line[0];
    assert!(rewrite::rewrite(repository.path(), &repository.git_dir(), &late).is_err());
    assert_eq!((repository.head(), repository.backup()), (head, None));
}

#[test]
fn a_refused_message_changes_nothing() {
    let repository: Repository = Repository::new();
    let head: ObjectId = repository.head();
    repository.write(".git/hooks/commit-msg", "#!/bin/sh\necho no way >&2\nexit 1\n");
    repository.write("one.txt", "not committed");
    let error: anyhow::Error = repository.rewrite(|steps| steps[1].message = "other".into()).unwrap_err();
    assert!(error.to_string().contains("no way"), "{error}");
    assert_eq!((repository.head(), repository.backup()), (head, None));
    assert_eq!(std::fs::read_to_string(repository.path().join("one.txt")).unwrap(), "not committed");
}

#[test]
fn messages_survive_conflicts() {
    let repository: Repository = Repository::new();
    let before: ObjectId = repository.head();
    repository.commit("five", "one.txt", "five");
    repository.commit("six", "one.txt", "six");
    let tip: ObjectId = repository.head();
    let outcome: Outcome = repository
        .rewrite(|steps| {
            steps[4].action = Action::Drop;
            steps[5].message = "seven".into();
        })
        .unwrap();
    assert_eq!(outcome, Outcome::Conflicts);
    let status: status::Status = status::read(repository.path(), &repository.git_dir()).unwrap();
    assert_eq!((status.operation, status.rebased.as_deref()), (Some(Operation::Rebase), Some("main")));
    assert_eq!(repository.backup().unwrap().after, None);
    repository.write("one.txt", "seven");
    repository.git(&["add", "one.txt"]);
    repository.git(&["rebase", "--continue"]);
    assert_eq!(repository.log(), ["one", "two", "three", "four", "seven"]);
    assert_eq!(repository.git(&["rev-parse", "HEAD~1"]), before.to_string());
    let (rewritten, git_dir): (ObjectId, PathBuf) = (repository.head(), repository.git_dir());
    assert_eq!(rewrite::settle_backups(repository.path(), &git_dir)["main"].after, Some(rewritten));

    rewrite::restore(repository.path(), &repository.git_dir(), repository.head()).unwrap();
    assert_eq!(repository.head(), tip);
}

#[test]
fn tells_when_uncommitted_changes_conflict_with_the_new_commits() {
    let repository: Repository = Repository::new();
    repository.write("one.txt", "edited");
    let plan: Plan = repository.plan(|steps| steps[3].action = Action::Drop);
    assert_eq!(rewrite::rewrite(repository.path(), &repository.git_dir(), &plan).unwrap(), Outcome::Done);
    assert_eq!(std::fs::read_to_string(repository.path().join("one.txt")).unwrap(), "edited");

    repository.git(&["commit", "-q", "-a", "-m", "five"]);
    repository.write("three.txt", "edited");
    let plan: Plan = repository.plan(|steps| steps[2].action = Action::Drop);
    assert_eq!(rewrite::rewrite(repository.path(), &repository.git_dir(), &plan).unwrap(), Outcome::Stashed);
    assert_eq!(repository.git(&["show", "stash@{0}:three.txt"]).trim(), "edited");
}

#[test]
fn a_rebase_that_is_given_up_leaves_no_backup() {
    let repository: Repository = Repository::new();
    repository.commit("five", "one.txt", "five");
    repository.commit("six", "one.txt", "six");
    repository.rewrite(|steps| steps[4].action = Action::Drop).unwrap();
    assert_eq!(rewrite::settle_backups(repository.path(), &repository.git_dir())["main"].after, None);
    repository.git(&["rebase", "--abort"]);
    assert!(rewrite::settle_backups(repository.path(), &repository.git_dir()).is_empty());
}

#[test]
fn goes_back_and_forth() {
    let repository: Repository = Repository::new();
    let (path, git_dir): (&Path, PathBuf) = (repository.path(), repository.git_dir());
    let before: ObjectId = repository.head();
    repository.rewrite(|steps| steps[1].action = Action::Drop).unwrap();
    let after: ObjectId = repository.head();
    repository.write("new.txt", "kept");
    rewrite::restore(path, &git_dir, after).unwrap();
    assert_eq!(repository.head(), before);
    assert!(repository.path().join("two.txt").exists() && repository.path().join("new.txt").exists());
    assert!(rewrite::restore(path, &git_dir, after).is_err());
    rewrite::restore(path, &git_dir, before).unwrap();
    assert_eq!(repository.head(), after);

    // a commit that was undone
    let last: ObjectId = ObjectId::from_hex(repository.git(&["rev-parse", "HEAD~1"]).as_bytes()).unwrap();
    rewrite::reset(path, &git_dir, "--soft", last).unwrap();
    assert_eq!(repository.git(&["diff", "--cached", "--name-only"]), "four.txt");
    assert!(repository.backup().unwrap().holds_after);
    rewrite::restore(path, &git_dir, last).unwrap();
    assert!(!repository.backup().unwrap().holds_after);
    assert_eq!((repository.head(), repository.git(&["status", "--porcelain"])), (after, "?? new.txt".to_owned()));
}

#[test]
fn never_loses_what_is_not_committed_when_going_back() {
    let repository: Repository = Repository::new();
    repository.rewrite(|steps| steps[1].action = Action::Drop).unwrap();
    let after: ObjectId = repository.head();
    repository.write("two.txt", "written since");
    assert!(rewrite::restore(repository.path(), &repository.git_dir(), after).is_err());
    assert_eq!(repository.head(), after);
    assert_eq!(std::fs::read_to_string(repository.path().join("two.txt")).unwrap(), "written since");
}

#[test]
fn pushed_commits_need_to_be_asked_for() {
    let (repository, remote) = Repository::new().with_remote();
    let pushed: ObjectId = repository.head();
    repository.commit("five", "five.txt", "five");
    assert!(repository.rewrite(|steps| steps[3].message = "other".into()).is_err());
    repository.rewrite(|steps| steps[4].message = "other".into()).unwrap();
    assert_eq!(repository.log()[4], "other");

    let mut plan: Plan = repository.plan(|steps| steps[3].action = Action::Drop);
    plan.includes_pushed = true;
    rewrite::rewrite(repository.path(), &repository.git_dir(), &plan).unwrap();

    // someone else pushes, and the background fetch even sees it
    let other: tempfile::TempDir = tempfile::tempdir().unwrap();
    command::run(other.path(), &["clone", "-q", "-b", "main", &remote.path().to_string_lossy(), "."]).unwrap();
    let identity: [&str; 4] = ["-c", "user.name=O", "-c", "user.email=o@example.com"];
    command::run(other.path(), &[&identity[..], &["commit", "-q", "--allow-empty", "-m", "theirs"]].concat()).unwrap();
    command::run(other.path(), &["push", "-q", "origin", "HEAD:main"]).unwrap();
    repository.git(&["fetch", "-q"]);
    let error: anyhow::Error = rewrite::force_push(repository.path(), "origin", "main", pushed).unwrap_err();
    assert!(error.to_string().starts_with("Someone pushed"), "{error:#}");
    let theirs: ObjectId = rewrite::head(other.path()).unwrap();
    rewrite::force_push(repository.path(), "origin", "main", theirs).unwrap();
    assert_eq!(rewrite::head(repository.path()).unwrap().to_string(), repository.git(&["rev-parse", "origin/main"]));
}

#[test]
fn the_history_tells_what_can_be_rewritten() {
    let (repository, _remote) = Repository::new().with_remote();
    let pushed: ObjectId = repository.head();
    repository.git(&["reset", "-q", "--hard", "HEAD~1"]);
    repository.commit("five", "five.txt", "five");
    let mut snapshot: Option<Snapshot> = None;
    let mut loader: LogLoader = LogLoader::open(repository.path()).unwrap();
    loader.load(&Scope::default(), |loaded| snapshot = Some(loaded)).unwrap();
    let snapshot: Snapshot = snapshot.unwrap();
    let subjects = |commits: Vec<u32>| -> Vec<String> {
        commits.iter().map(|&index| snapshot.subject(&snapshot.commits[index as usize]).to_owned()).collect()
    };
    let head: ObjectId = repository.head();
    let first: ObjectId = ObjectId::from_hex(repository.git(&["rev-parse", "HEAD~3"]).as_bytes()).unwrap();
    assert_eq!(subjects(snapshot.line(&head, &first).unwrap()), ["five", "three", "two", "one"]);
    assert!(snapshot.line(&head, &pushed).is_none());
    assert_eq!(subjects(snapshot.missing_from(&head, &pushed)), ["four"]);
    assert_eq!(subjects(snapshot.missing_from(&first, &head)), ["five", "three", "two"]);
    let tips = rustc_hash::FxHashSet::from_iter([pushed]);
    assert!(snapshot.is_in_any(&tips, &first) && snapshot.is_in_any(&tips, &pushed) && !snapshot.is_in_any(&tips, &head));
}

#[test]
fn stops_to_change_a_commit() {
    let repository: Repository = Repository::new();
    let before: ObjectId = repository.head();
    repository.write("one.txt", "not committed");
    let outcome = repository.rewrite(|steps| {
        steps[1].action = Action::Edit;
        steps[1].message = "two, changed".into();
    });
    assert_eq!(outcome.unwrap(), Outcome::Stopped);
    let status = status::read(repository.path(), &repository.git_dir()).unwrap();
    assert_eq!((status.operation, status.is_editing), (Some(Operation::Rebase), true));
    assert_eq!(repository.log(), ["one", "two"]);
    repository.write("two.txt", "better");
    repository.write("new.txt", "added");
    repository.write("aside.txt", "left alone");
    rewrite::proceed_edited(repository.path(), &["new.txt".into()]).unwrap();
    assert_eq!(repository.log(), ["one", "two, changed", "three", "four"]);
    assert_eq!(repository.git(&["show", "--format=", "--name-only", "HEAD~2"]), "new.txt\ntwo.txt");
    assert_eq!(repository.git(&["show", "HEAD~2:two.txt"]), "better");
    assert_eq!(repository.git(&["status", "--porcelain"]), "M one.txt\n?? aside.txt");
    assert!(!status::read(repository.path(), &repository.git_dir()).unwrap().is_editing);
    let backup: Backup = rewrite::settle_backups(repository.path(), &repository.git_dir()).remove("main").unwrap();
    assert_eq!((backup.before, backup.after), (before, Some(repository.head())));
}

#[test]
fn stops_at_several_commits_and_gives_up() {
    let repository: Repository = Repository::new();
    let before: ObjectId = repository.head();
    let edit = |steps: &mut Vec<Step>| {
        steps[0].action = Action::Edit;
        steps[1].action = Action::Fixup;
        steps[2].action = Action::Edit;
    };
    assert_eq!(repository.rewrite(edit).unwrap(), Outcome::Stopped);
    // nothing to change there
    rewrite::proceed_edited(repository.path(), &[]).unwrap();
    assert_eq!(repository.log(), ["one", "three"]);
    assert!(rewrite::is_editing(&repository.git_dir()));
    repository.git(&["rebase", "--abort"]);
    assert_eq!(repository.head(), before);
    assert_eq!(rewrite::settle_backups(repository.path(), &repository.git_dir()).len(), 0);
}

#[test]
fn amends_the_last_commit() {
    let repository: Repository = Repository::new();
    let before: ObjectId = repository.head();
    repository.write("four.txt", "changed");
    repository.write("new.txt", "new");
    repository.write("one.txt", "left out");
    let request: CommitRequest = CommitRequest {
        message: "last",
        paths: vec!["four.txt".into(), "new.txt".into()],
        untracked: vec!["new.txt".into()],
        unfollowed: Vec::new(),
        partial: Vec::new(),
        merging: false,
        is_amending: true,
    };
    // the branch moved since it was asked for
    let other: ObjectId = ObjectId::from_hex(repository.git(&["rev-parse", "HEAD~1"]).as_bytes()).unwrap();
    assert!(rewrite::amend(repository.path(), &repository.git_dir(), &request, other, false).is_err());
    rewrite::amend(repository.path(), &repository.git_dir(), &request, before, false).unwrap();
    assert_eq!(repository.log(), ["one", "two", "three", "last"]);
    assert_eq!(repository.git(&["show", "HEAD:four.txt"]), "changed");
    assert_eq!(repository.git(&["show", "HEAD:new.txt"]), "new");
    assert_eq!(repository.git(&["diff", "--name-only", "HEAD"]), "one.txt");

    rewrite::restore(repository.path(), &repository.git_dir(), repository.head()).unwrap();
    assert_eq!(repository.head(), before);
    assert_eq!(std::fs::read_to_string(repository.path().join("four.txt")).unwrap(), "changed");
    assert_eq!(std::fs::read_to_string(repository.path().join("new.txt")).unwrap(), "new");
}

#[test]
fn amends_the_message_alone_and_a_pushed_commit_only_when_asked() {
    let (repository, _remote): (Repository, tempfile::TempDir) = Repository::new().with_remote();
    repository.write("new.txt", "staged");
    repository.git(&["add", "new.txt"]);
    let request: CommitRequest = CommitRequest {
        message: "last",
        paths: Vec::new(),
        untracked: Vec::new(),
        unfollowed: Vec::new(),
        partial: Vec::new(),
        merging: false,
        is_amending: true,
    };
    assert!(rewrite::amend(repository.path(), &repository.git_dir(), &request, repository.head(), false).is_err());
    assert_eq!(repository.log(), ["one", "two", "three", "four"]);
    rewrite::amend(repository.path(), &repository.git_dir(), &request, repository.head(), true).unwrap();
    assert_eq!(repository.log(), ["one", "two", "three", "last"]);
    // what is staged stays out of it
    assert_eq!(repository.git(&["diff", "--cached", "--name-only"]), "new.txt");
}
