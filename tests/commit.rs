use mx_git_viewer::git::command::{self, CommitRequest, Side};
use mx_git_viewer::git::diff::{self, DiffSource, FileDiff, RowKind, RowSelection};
use mx_git_viewer::git::log::{LogLoader, Scope, Snapshot};
use mx_git_viewer::git::status::{self, ChangeKind, FileChange, Status};
use mx_git_viewer::git::details::{self, CommitDetails};
use mx_git_viewer::git::files;
use mx_git_viewer::git::ignore::ignore;
use std::path::Path;

fn write(root: &Path, name: &str, content: &str) {
    let path: std::path::PathBuf = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn repository() -> tempfile::TempDir {
    let root: tempfile::TempDir = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.com"],
        &["config", "core.autocrlf", "false"],
        &["config", "commit.gpgsign", "false"],
    ] {
        command::run(root.path(), args).unwrap();
    }
    root
}

fn read_status(root: &Path) -> Status {
    status::read(root, &root.join(".git")).unwrap()
}

fn commit(root: &Path, message: &str, paths: &[&str], untracked: &[&str]) {
    let owned = |paths: &[&str]| -> Vec<String> { paths.iter().map(|path| (*path).to_owned()).collect() };
    let request: CommitRequest<'_> =
        CommitRequest {
            message,
            paths: owned(paths),
            untracked: owned(untracked),
            unfollowed: Vec::new(),
            partial: Vec::new(),
            merging: false,
            is_amending: false,
        };
    command::commit(root, &request).unwrap();
}

#[test]
fn commits_only_the_selected_files() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    write(root, "a.txt", "one\n");
    write(root, "b.txt", "one\n");
    write(root, "gone.txt", "bye\n");
    let all: [&str; 3] = ["a.txt", "b.txt", "gone.txt"];
    commit(root, "first", &all, &all);

    write(root, "a.txt", "two\n");
    write(root, "b.txt", "two\n");
    write(root, "dossier/été [1].txt", "new\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    // staged by another tool, must stay out of the commit
    command::run(root, &["add", "b.txt"]).unwrap();
    commit(root, "feat: second\n\nbody", &["a.txt", "gone.txt", "dossier/été [1].txt"], &["dossier/été [1].txt"]);

    let left: Status = read_status(root);
    assert_eq!(left.changes.len(), 1);
    assert_eq!(left.changes[0].path, "b.txt");

    let mut last: Snapshot = Snapshot::default();
    LogLoader::open(root).unwrap().load(&Scope::default(), |snapshot| last = snapshot).unwrap();
    assert_eq!(last.len(), 2);
    let mut cached: Snapshot = Snapshot::default();
    LogLoader::open(root).unwrap().load(&Scope::default(), |snapshot| cached = snapshot).unwrap();
    assert_eq!(cached.subject(cached.commit_at(0)), last.subject(last.commit_at(0)));
    assert_eq!(cached.author(cached.commit_at(1)), last.author(last.commit_at(1)));
    assert_eq!(cached.commit_at(0).parents(&cached.extra_parents).len(), 1);
    assert_eq!(last.subject(last.commit_at(0)), "feat: second");
    let repo: gix::Repository = gix::open(root).unwrap();
    let commit: CommitDetails = details::read(&repo, last.commit_at(0).id, details::Renames::Similar).unwrap();
    assert_eq!(commit.message, "feat: second\n\nbody");
    let changes: Vec<(&str, ChangeKind)> =
        commit.changes.iter().map(|change| (change.path.as_str(), change.kind)).collect();
    assert_eq!(
        changes,
        [
            ("a.txt", ChangeKind::Modified),
            ("dossier/été [1].txt", ChangeKind::Added),
            ("gone.txt", ChangeKind::Deleted),
        ]
    );
    let source: DiffSource = DiffSource::Commit { id: commit.id, parent: commit.parents.first().copied() };
    let file: FileDiff = diff::read(root, &source, &commit.changes[1], true).unwrap();
    assert_eq!(file.rows[0].kind, RowKind::Added);
}

#[test]
fn commits_renames() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    write(root, "before.txt", "some\ncontent\nto\nfollow\n");
    commit(root, "first", &["before.txt"], &["before.txt"]);
    command::run(root, &["mv", "before.txt", "after.txt"]).unwrap();
    let status: Status = read_status(root);
    assert_eq!(status.changes[0].kind, ChangeKind::Renamed);
    let paths: Vec<&str> = status.changes[0].all_paths().map(String::as_str).collect();
    commit(root, "renamed", &paths, &[]);
    assert!(read_status(root).changes.is_empty());
}

#[test]
fn a_new_repository_can_be_read_before_its_first_commit() {
    let directory: tempfile::TempDir = repository();
    let mut last: Option<Snapshot> = None;
    LogLoader::open(directory.path()).unwrap().load(&Scope::default(), |snapshot| last = Some(snapshot)).unwrap();
    assert!(last.unwrap().is_empty());
}

#[test]
fn accepting_a_side_resolves_edits_and_deletions() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    let all: [&str; 4] = ["ours.txt", "theirs.txt", "gone-here.txt", "gone-there.txt"];
    for name in all {
        write(root, name, "base\n");
    }
    commit(root, "base", &all, &all);
    command::run(root, &["checkout", "-q", "-b", "other"]).unwrap();
    for name in ["ours.txt", "theirs.txt", "gone-here.txt"] {
        write(root, name, "their edit\n");
    }
    std::fs::remove_file(root.join("gone-there.txt")).unwrap();
    commit(root, "other", &all, &[]);
    command::run(root, &["checkout", "-q", "main"]).unwrap();
    for name in ["ours.txt", "theirs.txt", "gone-there.txt"] {
        write(root, name, "our edit\n");
    }
    std::fs::remove_file(root.join("gone-here.txt")).unwrap();
    commit(root, "main", &all, &[]);
    assert!(command::run(root, &["merge", "other"]).is_err());
    let conflicted: Status = read_status(root);
    assert_eq!(conflicted.changes.iter().filter(|change| change.kind == ChangeKind::Conflicted).count(), 4);

    let paths = |names: &[&str]| -> Vec<String> { names.iter().map(|name| (*name).to_owned()).collect() };
    command::accept_side(root, Side::Ours, &paths(&["ours.txt", "gone-here.txt"])).unwrap();
    command::accept_side(root, Side::Theirs, &paths(&["theirs.txt", "gone-there.txt"])).unwrap();

    let resolved: Status = read_status(root);
    assert!(resolved.changes.iter().all(|change| change.kind != ChangeKind::Conflicted));
    assert_eq!(std::fs::read_to_string(root.join("ours.txt")).unwrap(), "our edit\n");
    assert_eq!(std::fs::read_to_string(root.join("theirs.txt")).unwrap(), "their edit\n");
    assert!(!root.join("gone-here.txt").exists());
    assert!(!root.join("gone-there.txt").exists());
}

fn partial(root: &Path, path: &str, rows: &[usize]) -> (FileChange, RowSelection) {
    let change: FileChange = read_status(root).changes.into_iter().find(|change| change.path == path).unwrap();
    let diff: FileDiff = diff::read(root, &DiffSource::Worktree, &change, true).unwrap();
    let selection: RowSelection = rows.iter().map(|&row| diff.rows[row].key.unwrap()).collect();
    (change, selection)
}

fn committed(root: &Path, path: &str) -> String {
    String::from_utf8(command::read(root, &["show", &format!("HEAD:{path}")]).unwrap()).unwrap()
}

#[test]
fn commits_only_the_selected_lines() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    let all: [&str; 3] = ["a.txt", "b.txt", "staged.txt"];
    write(root, "a.txt", "1\n2\n3\n4\n5\n");
    write(root, "b.txt", "base\n");
    write(root, "staged.txt", "base\n");
    commit(root, "base", &all, &all);

    write(root, "a.txt", "one\ntwo\nthree\n4\n5\nsix\n");
    write(root, "b.txt", "whole\n");
    write(root, "staged.txt", "staged\n");
    write(root, "été [1].txt", "first\nsecond\n");
    command::run(root, &["add", "staged.txt"]).unwrap();
    let request: CommitRequest<'_> = CommitRequest {
        message: "partial",
        paths: vec!["b.txt".into()],
        untracked: Vec::new(),
        unfollowed: Vec::new(),
        partial: vec![partial(root, "a.txt", &[1, 5]), partial(root, "été [1].txt", &[1])],
        merging: false,
        is_amending: false,
    };
    command::commit(root, &request).unwrap();

    assert_eq!(committed(root, "a.txt"), "1\ntwo\n3\n4\n5\nsix\n");
    assert_eq!(committed(root, "b.txt"), "whole\n");
    assert_eq!(committed(root, "été [1].txt"), "second\n");
    assert_eq!(committed(root, "staged.txt"), "base\n");
    // the working tree is untouched and the other staged file is still staged
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "one\ntwo\nthree\n4\n5\nsix\n");
    assert_eq!(command::run(root, &["diff", "--cached", "--name-only"]).unwrap(), "staged.txt");
    let left: Vec<String> = read_status(root).changes.into_iter().map(|change| change.path).collect();
    assert_eq!(left, ["a.txt", "staged.txt", "été [1].txt"]);
}

#[test]
fn an_ignored_file_leaves_the_repository_and_stays_on_the_disk() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    let all: [&str; 3] = ["a [1].txt", "b.txt", "staged.txt"];
    for name in all {
        write(root, name, "base\n");
    }
    commit(root, "base", &all, &all);
    write(root, "a [1].txt", "local\n");
    write(root, "staged.txt", "staged\n");
    command::run(root, &["add", "staged.txt"]).unwrap();

    let ignored: [String; 1] = ["a [1].txt".to_owned()];
    ignore(root, &ignored, &ignored).unwrap();
    let kinds: Vec<(String, ChangeKind)> =
        read_status(root).changes.into_iter().map(|change| (change.path, change.kind)).collect();
    assert!(kinds.contains(&("a [1].txt".to_owned(), ChangeKind::Deleted)), "{kinds:?}");

    let request: CommitRequest<'_> = CommitRequest {
        message: "ignore",
        paths: vec![".gitignore".into()],
        untracked: vec![".gitignore".into()],
        unfollowed: ignored.to_vec(),
        partial: Vec::new(),
        merging: false,
        is_amending: false,
    };
    command::commit(root, &request).unwrap();

    assert_eq!(command::run(root, &["ls-tree", "--name-only", "HEAD"]).unwrap(), ".gitignore\nb.txt\nstaged.txt");
    assert_eq!(std::fs::read_to_string(root.join("a [1].txt")).unwrap(), "local\n");
    let left: Vec<String> = read_status(root).changes.into_iter().map(|change| change.path).collect();
    assert_eq!(left, ["staged.txt"]);
}

#[test]
fn selected_lines_keep_the_line_endings_of_the_repository() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    command::run(root, &["config", "core.autocrlf", "true"]).unwrap();
    write(root, "a.txt", "1\r\n2\r\n");
    commit(root, "base", &["a.txt"], &["a.txt"]);
    write(root, "a.txt", "one\r\ntwo\r\n");
    write(root, "new.txt", "x\r\ny");
    let request: CommitRequest<'_> = CommitRequest {
        message: "partial",
        paths: Vec::new(),
        untracked: Vec::new(),
        unfollowed: Vec::new(),
        partial: vec![partial(root, "a.txt", &[1]), partial(root, "new.txt", &[1])],
        merging: false,
        is_amending: false,
    };
    command::commit(root, &request).unwrap();
    assert_eq!(committed(root, "a.txt"), "1\ntwo\n");
    assert_eq!(committed(root, "new.txt"), "y");
    assert_eq!(command::run(root, &["rev-list", "--count", "HEAD"]).unwrap(), "2");
}

#[test]
fn a_renamed_file_can_be_committed_in_part() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    let lines: String = (0..40).map(|line| format!("line {line}\n")).collect();
    write(root, "before.txt", &lines);
    commit(root, "base", &["before.txt"], &["before.txt"]);
    command::run(root, &["mv", "before.txt", "after.txt"]).unwrap();
    write(root, "after.txt", &lines.replace("line 3\n", "third\n").replace("line 9\n", "ninth\n"));
    let request: CommitRequest<'_> = CommitRequest {
        message: "partial",
        paths: Vec::new(),
        untracked: Vec::new(),
        unfollowed: Vec::new(),
        partial: vec![partial(root, "after.txt", &[3])],
        merging: false,
        is_amending: false,
    };
    command::commit(root, &request).unwrap();
    assert_eq!(command::run(root, &["ls-tree", "--name-only", "HEAD"]).unwrap(), "after.txt");
    assert_eq!(committed(root, "after.txt"), lines.replace("line 3\n", "third\n"));
    let left: Vec<(String, ChangeKind)> =
        read_status(root).changes.into_iter().map(|change| (change.path, change.kind)).collect();
    assert_eq!(left, [("after.txt".to_owned(), ChangeKind::Modified)]);
}

#[test]
fn refuses_lines_that_changed_since_their_selection() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    write(root, "a.txt", "1\n2\n");
    commit(root, "base", &["a.txt"], &["a.txt"]);
    write(root, "a.txt", "one\n2\n");
    let selected: (FileChange, RowSelection) = partial(root, "a.txt", &[0]);
    write(root, "a.txt", "uno\n2\n");
    let request: CommitRequest<'_> = CommitRequest {
        message: "partial",
        paths: Vec::new(),
        untracked: Vec::new(),
        unfollowed: Vec::new(),
        partial: vec![selected],
        merging: false,
        is_amending: false,
    };
    assert!(command::commit(root, &request).is_err());
    assert_eq!(committed(root, "a.txt"), "1\n2\n");
}

#[test]
fn lists_directories_and_ignored_paths() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    write(root, ".gitignore", "target/\n*.log\n");
    std::fs::create_dir_all(root.join("target/debug")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    write(root, "target/debug/app.exe", "x");
    write(root, "src/main.rs", "x");
    write(root, "src/run.log", "x");
    let names: Vec<(String, bool)> = files::read_directory(root, "")
        .unwrap()
        .into_iter()
        .map(|entry| (entry.name, entry.is_directory))
        .collect();
    assert_eq!(names, [("src".to_owned(), true), ("target".to_owned(), true), (".gitignore".to_owned(), false)]);
    let mut ignored: Vec<String> = files::read_ignored(root).unwrap().into_iter().collect();
    ignored.sort();
    assert_eq!(ignored, ["src/run.log", "target/"]);
}

#[test]
fn tells_which_commits_a_branch_holds() {
    let directory: tempfile::TempDir = repository();
    let root: &Path = directory.path();
    let committed = |name: &str| -> gix::ObjectId {
        command::run(root, &["commit", "-q", "--allow-empty", "-m", name]).unwrap();
        command::run(root, &["rev-parse", "HEAD"]).unwrap().parse().unwrap()
    };
    let base: gix::ObjectId = committed("base");
    let old: gix::ObjectId = committed("old");
    command::run(root, &["checkout", "-q", "-b", "side", &base.to_string()]).unwrap();
    let side: gix::ObjectId = committed("side");
    command::run(root, &["checkout", "-q", "main"]).unwrap();
    let last: gix::ObjectId = committed("last");

    let mut history: Snapshot = Snapshot::default();
    LogLoader::open(root).unwrap().load(&Scope::default(), |snapshot| history = snapshot).unwrap();
    assert!(history.holds(&last, &last) && history.holds(&last, &old) && history.holds(&last, &base));
    assert!(history.holds(&side, &base));
    assert!(!history.holds(&last, &side) && !history.holds(&side, &old) && !history.holds(&old, &last));
}
