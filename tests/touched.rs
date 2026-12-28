//! A status read again where files changed must be the one of a complete read.

use mx_git_viewer::git::status::{self, ChangeKind, Status};
use mx_git_viewer::git::touched::{self, Touched};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Repository {
    _directory: tempfile::TempDir,
    root: PathBuf,
}

impl Repository {
    fn new(files: &[&str]) -> Self {
        let directory: tempfile::TempDir = tempfile::tempdir().unwrap();
        let repository: Self = Self { root: directory.path().to_owned(), _directory: directory };
        repository.git(&["init", "--quiet"]);
        for (name, value) in [("user.name", "test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
            repository.git(&["config", name, value]);
        }
        for file in files {
            repository.write(file, &text_of(file));
        }
        repository.git(&["add", "--all"]);
        repository.git(&["commit", "--quiet", "--message", "first"]);
        repository
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git").current_dir(&self.root).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    fn write(&self, path: &str, text: &str) {
        let path: PathBuf = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self) -> Status {
        status::read(&self.root, &self.root.join(".git")).unwrap()
    }

    fn read_touched(&self, known: &Status, touched: &Touched) -> Option<Status> {
        touched::read(&self.root, &self.root.join(".git"), known, touched)
    }

    /// Reads what an edit changed, and checks it against a complete read.
    fn follow(&self, known: &Status, paths: &[(&str, bool)]) -> Status {
        let status: Status = self.read_touched(known, &touched(paths)).expect("read without everything else");
        assert_eq!(status, self.read(), "after {paths:?}");
        status
    }
}

/// Long enough for Git to recognize a file that was renamed and edited.
fn text_of(file: &str) -> String {
    (0..20).map(|line| format!("{file} {line}\n")).collect()
}

fn touched(paths: &[(&str, bool)]) -> Touched {
    let mut touched: Touched = Touched::default();
    for (path, is_edit) in paths {
        touched.add(Path::new(path), *is_edit);
    }
    touched
}

fn kind_of(status: &Status, path: &str) -> Option<ChangeKind> {
    status.changes.iter().find(|change| change.path == path).map(|change| change.kind)
}

#[test]
fn follows_files_that_change_come_and_go() {
    let repository: Repository = Repository::new(&["a.txt", "dir/b.txt", "dir/c.txt", "z.txt"]);
    let mut status: Status = repository.read();
    repository.write("a.txt", "edited");
    status = repository.follow(&status, &[("a.txt", true)]);
    repository.write("dir/new.txt", "new");
    status = repository.follow(&status, &[("dir", true), ("dir/new.txt", false)]);
    std::fs::remove_file(repository.root.join("z.txt")).unwrap();
    status = repository.follow(&status, &[("z.txt", false)]);
    assert_eq!(status.changes.len(), 3);
    repository.write("a.txt", &text_of("a.txt"));
    repository.write("z.txt", &text_of("z.txt"));
    std::fs::remove_file(repository.root.join("dir/new.txt")).unwrap();
    status = repository.follow(&status, &[("a.txt", true), ("z.txt", false), ("dir/new.txt", false)]);
    assert!(status.changes.is_empty());
}

#[test]
fn follows_directories_that_move_with_what_they_hold() {
    let repository: Repository = Repository::new(&["dir/b.txt", "dir/deep/c.txt", "directory.txt"]);
    let mut status: Status = repository.read();
    std::fs::rename(repository.root.join("dir"), repository.root.join("moved")).unwrap();
    status = repository.follow(&status, &[("dir", false), ("moved", false)]);
    assert_eq!(kind_of(&status, "moved/deep/c.txt"), Some(ChangeKind::Untracked));
    assert_eq!(kind_of(&status, "dir/b.txt"), Some(ChangeKind::Deleted));
    std::fs::rename(repository.root.join("moved"), repository.root.join("dir")).unwrap();
    status = repository.follow(&status, &[("dir", false), ("moved", false)]);
    assert!(status.changes.is_empty());
}

#[test]
fn leaves_ignored_files_out() {
    let repository: Repository = Repository::new(&["a.txt"]);
    repository.write(".gitignore", "build/\n*.log\n");
    let status: Status = repository.read();
    repository.write("build/out.bin", "x");
    repository.write("some.log", "x");
    repository.follow(&status, &[("build", false), ("build/out.bin", false), ("some.log", false)]);
}

#[test]
fn keeps_renames_whole() {
    let repository: Repository = Repository::new(&["old.txt", "other.txt"]);
    repository.git(&["mv", "old.txt", "new.txt"]);
    let mut status: Status = repository.read();
    assert_eq!(kind_of(&status, "new.txt"), Some(ChangeKind::Renamed));
    repository.write("new.txt", &format!("{}more\n", text_of("old.txt")));
    status = repository.follow(&status, &[("new.txt", true)]);
    assert_eq!(kind_of(&status, "new.txt"), Some(ChangeKind::Renamed));
    repository.write("old.txt", "back");
    status = repository.follow(&status, &[("old.txt", false)]);
    std::fs::remove_file(repository.root.join("new.txt")).unwrap();
    repository.follow(&status, &[("new.txt", false)]);
}

#[test]
fn finds_a_rename_that_a_deletion_completes() {
    let repository: Repository = Repository::new(&["old.txt", "other.txt"]);
    repository.write("new.txt", &text_of("old.txt"));
    repository.git(&["add", "--intent-to-add", "new.txt"]);
    let mut status: Status = repository.read();
    assert_eq!(kind_of(&status, "new.txt"), Some(ChangeKind::Added));
    std::fs::remove_file(repository.root.join("old.txt")).unwrap();
    status = repository.follow(&status, &[("old.txt", false)]);
    assert_eq!(kind_of(&status, "new.txt"), Some(ChangeKind::Renamed));
}

#[test]
fn leaves_what_is_only_in_the_index_to_a_complete_read() {
    let repository: Repository = Repository::new(&["a.txt"]);
    repository.write("staged.txt", "x");
    repository.git(&["add", "staged.txt"]);
    let status: Status = repository.read();
    std::fs::remove_file(repository.root.join("staged.txt")).unwrap();
    assert_eq!(repository.read_touched(&status, &touched(&[("staged.txt", false)])), None);
    assert_eq!(repository.read_touched(&repository.read(), &touched(&[("a.txt", true)])), None);
}

#[test]
fn leaves_other_repositories_to_a_complete_read() {
    let repository: Repository = Repository::new(&["a.txt"]);
    repository.write("inner/file.txt", "x");
    let status: Status = repository.read();
    let inner: PathBuf = repository.root.join("inner");
    assert!(Command::new("git").current_dir(&inner).args(["init", "--quiet"]).status().unwrap().success());
    assert_eq!(repository.read_touched(&status, &touched(&[("inner/file.txt", true)])), None);
    repository.write("inner/.gitmodules", "");
    repository.write(".gitmodules", "");
    assert_eq!(repository.read_touched(&status, &touched(&[("a.txt", true)])), None);
}

#[cfg(windows)]
#[test]
fn does_not_depend_on_the_case_of_names() {
    let repository: Repository = Repository::new(&["Read.txt", "Dir/File.txt"]);
    let mut status: Status = repository.read();
    std::fs::rename(repository.root.join("Read.txt"), repository.root.join("READ.txt")).unwrap();
    status = repository.follow(&status, &[("Read.txt", false), ("READ.txt", false)]);
    repository.write("READ.txt", "edited");
    status = repository.follow(&status, &[("READ.txt", true)]);
    assert_eq!(kind_of(&status, "Read.txt"), Some(ChangeKind::Modified));
    repository.write("Dir/File.txt", "edited");
    repository.follow(&status, &[("dir/file.txt", true)]);
}

/// Many edits of any kind, with the index changed now and then.
#[test]
fn agrees_with_complete_reads_whatever_happens() {
    let names: Vec<String> = (0..12).map(|index| format!("{}/f{index}.txt", ["a", "a/b", "c"][index % 3])).collect();
    let files: Vec<&str> = names.iter().map(String::as_str).collect();
    let repository: Repository = Repository::new(&files);
    let mut status: Status = repository.read();
    let mut seed: u64 = 7;
    let mut random = |limit: usize| -> usize {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % limit
    };
    let mut partial: usize = 0;
    for step in 0..60 {
        let file: &str = files[random(files.len())];
        let path: PathBuf = repository.root.join(file);
        let new: String = format!("{}/n{}.txt", ["a", "c", "d"][random(3)], random(6));
        let mut paths: Vec<(&str, bool)> = vec![(file, false)];
        match random(7) {
            0 | 1 => repository.write(file, &format!("{}{step}\n", text_of(file))),
            2 => repository.write(file, &text_of(file)),
            3 => drop(std::fs::remove_file(&path)),
            4 => {
                repository.write(&new, &text_of(file));
                paths.push((&new, false));
            }
            5 if path.exists() => {
                std::fs::create_dir_all(repository.root.join(&new).parent().unwrap()).unwrap();
                std::fs::rename(&path, repository.root.join(&new)).unwrap();
                paths.push((&new, false));
            }
            _ => {
                let args: &[&str] = [&["add", "--all"][..], &["reset", "--quiet"], &["add", "--intent-to-add", "."]][random(3)];
                repository.git(args);
                status = repository.read();
                continue;
            }
        }
        let expected: Status = repository.read();
        if let Some(read) = repository.read_touched(&status, &touched(&paths)) {
            assert_eq!(read, expected, "step {step}: {paths:?}");
            partial += 1;
        }
        status = expected;
    }
    assert!(partial > 15, "only {partial} partial reads");
}
