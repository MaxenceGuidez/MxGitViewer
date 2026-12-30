use mx_git_viewer::git::blame::{self, Blame, Origin, Target};
use mx_git_viewer::git::{ObjectId, command};
use std::path::Path;

fn commit(folder: &Path, message: &str, name: &str, text: &str) {
    std::fs::write(folder.join(name), text).unwrap();
    command::run(folder, &["add", "--all"]).unwrap();
    command::run(folder, &["commit", "-q", "-m", message]).unwrap();
}

fn repository() -> tempfile::TempDir {
    let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Zoé Test"],
        &["config", "user.email", "test@example.com"],
        &["config", "core.autocrlf", "false"],
        &["config", "commit.gpgsign", "false"],
    ] {
        command::run(folder.path(), args).unwrap();
    }
    folder
}

fn subjects(blame: &Blame, count: usize) -> Vec<String> {
    let of = |line: usize| blame.origin(blame.origin_of(line)?).map(|origin: &Origin| origin.subject.clone());
    (0..count).map(|line| of(line).unwrap_or_default()).collect()
}

fn target(commit: Option<ObjectId>, names: &[&str]) -> Target {
    Target { commit, names: names.iter().map(|name| (*name).to_owned()).collect() }
}

fn read(path: &Path, commit: Option<ObjectId>, names: &[&str]) -> Blame {
    let mut blame: Blame = Blame::default();
    blame::read(path, &target(commit, names), |findings| {
        blame.add(findings);
        true
    })
    .unwrap();
    blame
}

#[test]
fn an_old_version_does_not_know_what_came_after() {
    let folder: tempfile::TempDir = repository();
    let path: &Path = folder.path();
    commit(path, "First", "old.txt", "one\ntwo\n");
    commit(path, "Second", "old.txt", "one\nTWO\nthree\n");
    command::run(path, &["mv", "old.txt", "new.txt"]).unwrap();
    commit(path, "Third", "new.txt", "ONE\nTWO\nthree\n");
    let id_of = |name: &str| ObjectId::from_hex(command::run(path, &["rev-parse", name]).unwrap().as_bytes()).ok();
    assert_eq!(subjects(&read(path, id_of("HEAD"), &["new.txt"]), 3), ["Third", "Second", "Second"]);
    assert_eq!(subjects(&read(path, id_of("HEAD~1"), &["old.txt"]), 3), ["First", "Second", "Second"]);
    assert_eq!(subjects(&read(path, id_of("HEAD~2"), &["old.txt"]), 3), ["First", "First", ""]);
}

#[test]
fn each_line_has_its_commit_even_across_a_rename() {
    let folder: tempfile::TempDir = repository();
    let path: &Path = folder.path();
    commit(path, "Écrit", "old name.txt", "one\ntwo\nthree\nfour\n");
    command::run(path, &["mv", "old name.txt", "été.txt"]).unwrap();
    commit(path, "Second", "été.txt", "one\nTWO\nthree\nfour\n");
    commit(path, "Third", "été.txt", "one\nTWO\nthree\nfour\nfive\n");
    // what is not committed does not count
    std::fs::write(path.join("été.txt"), "zero\none\n").unwrap();
    let blame: Blame = read(path, None, &["old name.txt", "été.txt"]);
    assert_eq!(subjects(&blame, 6), ["Écrit", "Second", "Écrit", "Écrit", "Third", ""]);
    let origin: &Origin = blame.origin(blame.origin_of(0).unwrap()).unwrap();
    assert_eq!(origin.author, "Zoé Test");
    assert_eq!(origin.id.to_string(), command::run(path, &["rev-parse", "HEAD~2"]).unwrap());
}

#[test]
fn a_file_without_any_commit_is_an_error() {
    let folder: tempfile::TempDir = repository();
    commit(folder.path(), "First", "a.txt", "a\n");
    let error: anyhow::Error = blame::read(folder.path(), &target(None, &["b.txt"]), |_| true).unwrap_err();
    assert!(error.to_string().contains("b.txt"), "{error:#}");
}
