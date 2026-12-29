use mx_git_viewer::filesystem::text::TextFile;
use mx_git_viewer::git::command;
use mx_git_viewer::git::merge::{self, Answer, Merge, Reading};
use mx_git_viewer::git::status::Operation;
use std::path::Path;
use std::process::Command;

const BASE: &str = "one\ntwo\nthree\nfour\nfive\n";

struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    /// "a file.txt" is `yours` on main and `theirs` on other. None deletes it.
    fn new(base: Option<&str>, yours: Option<&str>, theirs: Option<&str>) -> Self {
        let repository: Self = Self { root: tempfile::tempdir().unwrap() };
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "core.autocrlf", "false"],
            &["config", "commit.gpgsign", "false"],
        ] {
            repository.git(args);
        }
        repository.commit("base", base);
        repository.git(&["checkout", "-q", "-b", "other"]);
        repository.commit("theirs", theirs);
        repository.git(&["checkout", "-q", "main"]);
        repository.commit("yours", yours);
        repository
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(self.path(), args).unwrap()
    }

    fn file(&self) -> std::path::PathBuf {
        self.path().join("a file.txt")
    }

    fn commit(&self, message: &str, text: Option<&str>) {
        match text {
            Some(text) => std::fs::write(self.file(), text).unwrap(),
            None => drop(std::fs::remove_file(self.file())),
        }
        self.git(&["add", "--all"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
    }

    fn read(&self, operation: Operation) -> Option<Reading> {
        merge::read(self.path(), "a file.txt", Some(operation)).unwrap()
    }

    fn texts(&self, operation: Operation) -> (Merge, TextFile) {
        let Some(Reading::Texts(merge, file)) = self.read(operation) else { panic!("not in conflict") };
        (*merge, file)
    }
}

#[test]
fn a_merge_is_read_answered_and_started_over() {
    let repository: Repository =
        Repository::new(Some(BASE), Some("one\nyours\nthree\nfour\nfive\n"), Some("one\ntheirs\nthree\nfour\nFIVE\n"));
    assert!(repository.read(Operation::Merge).is_none());
    assert!(command::run(repository.path(), &["merge", "other"]).is_err());
    let (mut merge, file): (Merge, TextFile) = repository.texts(Operation::Merge);
    assert_eq!(merge.titles, ["main", "other"]);
    assert_eq!(merge.result(), "one\ntwo\nthree\nfour\nFIVE\n");
    assert_eq!(merge.disk(), file.text);
    let result: String = merge.resolve(&[0], Answer::Yours);
    merge.follow(&result);
    std::fs::write(repository.file(), merge.disk()).unwrap();

    // answered, yet not marked as resolved
    let (again, _): (Merge, TextFile) = repository.texts(Operation::Merge);
    assert!(again.is_same(&merge));
    assert_eq!((again.count(), again.result()), (0, "one\nyours\nthree\nfour\nFIVE\n"));
    assert_eq!(again.titles, ["main", "other"]);

    merge::start_over(repository.path(), "a file.txt").unwrap();
    let (over, _): (Merge, TextFile) = repository.texts(Operation::Merge);
    assert_eq!((over.open(), over.result()), (1, "one\ntwo\nthree\nfour\nFIVE\n"));
    assert_eq!(over.titles, ["main", "other"]);
}

#[test]
fn your_commits_stay_yours_in_a_rebase() {
    let repository: Repository =
        Repository::new(Some(BASE), Some("one\nyours\nthree\nfour\nfive\n"), Some("one\ntheirs\nthree\nfour\nfive\n"));
    assert!(command::run(repository.path(), &["rebase", "other"]).is_err());
    let (merge, _): (Merge, TextFile) = repository.texts(Operation::Rebase);
    assert_eq!(merge.side(0), "one\nyours\nthree\nfour\nfive\n");
    assert!(merge.titles[0].ends_with("(yours)") && merge.titles[1].ends_with("(theirs)"), "{:?}", merge.titles);
    std::fs::write(repository.file(), "done").unwrap();
    assert_eq!(repository.texts(Operation::Rebase).0.titles, merge.titles);
}

#[test]
fn line_endings_of_the_disk_do_not_matter() {
    let repository: Repository = Repository::new(Some("a\nb\n"), Some("a\nyours\n"), Some("a\ntheirs\n"));
    repository.git(&["config", "core.autocrlf", "true"]);
    assert!(command::run(repository.path(), &["merge", "other"]).is_err());
    assert!(std::fs::read_to_string(repository.file()).unwrap().contains("\r\n"));
    let (merge, file): (Merge, TextFile) = repository.texts(Operation::Merge);
    assert_eq!((merge.result(), merge.disk()), ("a\nb\n", file.text));
}

#[test]
fn a_file_that_only_one_side_kept_has_no_text_to_merge() {
    let deleted: Repository = Repository::new(Some(BASE), Some("one\n"), None);
    assert!(command::run(deleted.path(), &["merge", "other"]).is_err());
    assert!(matches!(deleted.read(Operation::Merge), Some(Reading::Deleted { by_yours: false })));
    let deleted: Repository = Repository::new(Some(BASE), None, Some("one\n"));
    assert!(command::run(deleted.path(), &["merge", "other"]).is_err());
    assert!(matches!(deleted.read(Operation::Merge), Some(Reading::Deleted { by_yours: true })));
}

#[test]
fn a_file_added_by_both_can_be_merged() {
    let repository: Repository = Repository::new(None, Some("same\nyours\n"), Some("same\ntheirs\n"));
    assert!(command::run(repository.path(), &["merge", "other"]).is_err());
    let (mut merge, _): (Merge, TextFile) = repository.texts(Operation::Merge);
    let result: String = merge.resolve(&merge.open_ones(), Answer::TheirsThenYours);
    merge.follow(&result);
    assert_eq!(merge.disk(), "same\ntheirs\nyours\n");
}

#[test]
fn what_is_not_a_text_is_told() {
    let repository: Repository = Repository::new(Some("a\0"), Some("b\0"), Some("c\0"));
    assert!(command::run(repository.path(), &["merge", "other"]).is_err());
    assert!(matches!(repository.read(Operation::Merge), Some(Reading::NotText)));
}

/// Small generator, so that a failure comes back.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, faces: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % faces
    }

    /// Few different lines, so that many of them look alike.
    fn edit(&mut self, text: &[String]) -> Vec<String> {
        let mut edited: Vec<String> = Vec::new();
        for line in text {
            match self.roll(8) {
                0 => {}
                1 => edited.push(format!("line {}", self.roll(5))),
                2 => edited.extend([line.clone(), format!("line {}", self.roll(5))]),
                _ => edited.push(line.clone()),
            }
        }
        edited
    }
}

#[test]
fn any_merge_of_git_can_be_answered() {
    let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
    let merged = |options: &[&str]| -> String {
        let output = Command::new("git")
            .args(["merge-file", "-p"])
            .args(options)
            .args(["yours", "base", "theirs"])
            .current_dir(folder.path())
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let mut dice: Dice = Dice(7);
    let mut conflicts: usize = 0;
    for round in 0..40 {
        let base: Vec<String> = (0..12).map(|_| format!("line {}", dice.roll(5))).collect();
        let texts: [String; 3] =
            [dice.edit(&base), base.clone(), dice.edit(&base)].map(|lines| lines.iter().map(|line| format!("{line}\n")).collect());
        for (name, text) in ["yours", "base", "theirs"].iter().zip(&texts) {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        let [yours, base, theirs]: [String; 3] = texts;
        let disk: String = merged(&[]);
        let merge: Merge = Merge::new(base, [yours, theirs], false, &disk);
        assert_eq!(merge.disk(), disk, "round {round}");
        conflicts += merge.count();
        for (answer, option) in [(Answer::Yours, "--ours"), (Answer::Theirs, "--theirs"), (Answer::YoursThenTheirs, "--union")] {
            let mut merge: Merge = merge.clone();
            let result: String = merge.resolve(&merge.open_ones(), answer);
            merge.follow(&result);
            assert_eq!(merge.disk(), merged(&[option]), "{answer:?} in round {round}");
            let lines: usize = merge.blocks().iter().map(|block| block.lines[1].len()).sum();
            assert_eq!(lines, result.split('\n').count());
        }
    }
    assert!(conflicts > 20);
}
