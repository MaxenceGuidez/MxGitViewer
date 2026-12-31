use mx_git_viewer::git::command;
use mx_git_viewer::git::patches::{self, Patch};
use mx_git_viewer::git::{ObjectId, rewrite};
use std::path::{Path, PathBuf};

struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    fn new() -> Self {
        let repository: Self = Self { root: tempfile::Builder::new().prefix("a repo ").tempdir().unwrap() };
        std::fs::create_dir(repository.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "core.autocrlf", "false"],
            &["config", "commit.gpgsign", "false"],
            // some people have these, and nobody else could read their patches
            &["config", "diff.noprefix", "true"],
            &["config", "color.ui", "always"],
        ] {
            repository.git(args);
        }
        repository.write("a.txt", b"one\ntwo\nthree\n");
        repository.write("windows.txt", b"one\r\ntwo\r\n");
        repository.write("old.txt", b"moved\nwithout\nany\nchange\n");
        repository.write("image.bin", &[0, 1, 2, 3]);
        repository.git(&["add", "--all"]);
        repository.git(&["commit", "-q", "-m", "start"]);
        repository
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("shop")
    }

    fn git_dir(&self) -> PathBuf {
        self.path().join(".git")
    }

    fn patch(&self) -> PathBuf {
        self.root.path().join("été 1.patch")
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(&self.path(), args).unwrap()
    }

    fn write(&self, name: &str, text: &[u8]) {
        std::fs::write(self.path().join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.path().join(name)).unwrap()
    }

    fn head(&self) -> ObjectId {
        rewrite::head(&self.path()).unwrap()
    }

    /// Changes files of every kind.
    fn change(&self) -> Vec<String> {
        self.write("a.txt", "one\nté\nthree\n".as_bytes());
        self.write("windows.txt", b"one\r\n2\r\n");
        self.write("image.bin", &[0, 9, 9, 9]);
        self.write("new.txt", b"new\n");
        std::fs::rename(self.path().join("old.txt"), self.path().join("moved.txt")).unwrap();
        ["a.txt", "windows.txt", "image.bin", "new.txt", "old.txt", "moved.txt"].map(str::to_owned).into()
    }
}

fn read(repository: &Repository, file: &Path) -> Patch {
    patches::read(&repository.path(), file).unwrap()
}

#[test]
fn local_changes_travel_in_a_patch() {
    let (source, target): (Repository, Repository) = (Repository::new(), Repository::new());
    let paths: Vec<String> = source.change();
    source.write("aside.txt", b"not asked for");
    source.git(&["add", "aside.txt"]);
    let status: String = source.git(&["status", "--porcelain"]);
    patches::save_changes(&source.path(), &paths, &source.patch()).unwrap();
    assert_eq!(source.git(&["status", "--porcelain"]), status);
    let patch: Patch = read(&target, &source.patch());
    assert_eq!(patch.files.len(), 5);
    assert_eq!(patch.commits, Vec::<String>::new());
    patches::apply(&target.path(), &patch).unwrap();
    for name in ["a.txt", "windows.txt", "image.bin", "new.txt", "moved.txt"] {
        assert_eq!(target.read(name), source.read(name), "{name}");
    }
    assert!(!target.path().join("old.txt").exists() && !target.path().join("aside.txt").exists());
    // it does not fit twice, and nothing is done by halves
    let status: String = target.git(&["status", "--porcelain"]);
    assert!(patches::apply(&target.path(), &patch).is_err());
    assert_eq!(target.git(&["status", "--porcelain"]), status);
}

#[test]
fn a_commit_travels_with_its_author_and_its_message() {
    let (source, target): (Repository, Repository) = (Repository::new(), Repository::new());
    source.change();
    source.git(&["add", "--all"]);
    let message: &str = "feat: une très longue première ligne, que Git doit couper en plusieurs morceaux dans le patch\n\nWhy it's so";
    source.git(&["commit", "-q", "--author", "Zoé <zoe@example.com>", "-m", message]);
    patches::save_commit(&source.path(), source.head(), &source.patch()).unwrap();
    let before: ObjectId = target.head();
    let patch: Patch = read(&target, &source.patch());
    assert_eq!(patch.commits.len(), 1);
    patches::commit(&target.path(), &target.git_dir(), &patch).unwrap();
    assert_eq!(target.git(&["log", "-1", "--format=%an <%ae>%n%B"]), format!("Zoé <zoe@example.com>\n{message}"));
    assert_eq!(target.git(&["rev-parse", "HEAD^{tree}"]), source.git(&["rev-parse", "HEAD^{tree}"]));
    rewrite::restore(&target.path(), &target.git_dir(), target.head()).unwrap();
    assert_eq!(target.head(), before);
    // the same one as changes only
    patches::apply(&target.path(), &patch).unwrap();
    assert_eq!((target.head(), target.read("a.txt")), (before, source.read("a.txt")));
}

#[test]
fn a_commit_that_is_already_there_is_told() {
    let (source, target): (Repository, Repository) = (Repository::new(), Repository::new());
    source.write("a.txt", b"one\ntheirs\nthree\n");
    source.git(&["commit", "-q", "-a", "-m", "theirs"]);
    patches::save_commit(&source.path(), source.head(), &source.patch()).unwrap();
    let patch: Patch = read(&target, &source.patch());
    patches::commit(&target.path(), &target.git_dir(), &patch).unwrap();
    let after: ObjectId = target.head();
    let error: String = patches::commit(&target.path(), &target.git_dir(), &patch).unwrap_err().to_string();
    assert_eq!((error.as_str(), target.head()), ("Your branch already has the commits of this patch", after));
}

#[test]
fn a_commit_that_does_not_fit_leaves_nothing_behind() {
    let (source, target): (Repository, Repository) = (Repository::new(), Repository::new());
    source.write("a.txt", b"one\ntheirs\nthree\n");
    source.git(&["commit", "-q", "-a", "-m", "theirs"]);
    patches::save_commit(&source.path(), source.head(), &source.patch()).unwrap();
    target.write("a.txt", b"one\nmine\nthree\n");
    target.git(&["commit", "-q", "-a", "-m", "mine"]);
    target.write("windows.txt", b"not committed");
    let before: ObjectId = target.head();
    let patch: Patch = read(&target, &source.patch());
    assert!(patches::commit(&target.path(), &target.git_dir(), &patch).is_err());
    assert_eq!(target.head(), before);
    assert!(!target.git_dir().join("rebase-apply").exists());
    assert_eq!(target.git(&["status", "--porcelain"]), "M windows.txt");
}

#[test]
fn patches_that_windows_wrote_can_be_read() {
    let (source, target): (Repository, Repository) = (Repository::new(), Repository::new());
    source.write("a.txt", "one\nté\nthree\n".as_bytes());
    patches::save_changes(&source.path(), &["a.txt".into()], &source.patch()).unwrap();
    let text: String = std::fs::read_to_string(source.patch()).unwrap().replace('\n', "\r\n");
    let units: Vec<u8> = [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    std::fs::write(source.patch(), units).unwrap();
    patches::apply(&target.path(), &read(&target, &source.patch())).unwrap();
    assert_eq!(target.read("a.txt"), source.read("a.txt"));
}

#[test]
fn a_patch_cannot_write_outside_of_the_repository() {
    let repository: Repository = Repository::new();
    let outside: &str = "--- /dev/null\n+++ b/../outside.txt\n@@ -0,0 +1 @@\n+bad\n";
    let hook: &str = "diff --git a/.git/hooks/pre-commit b/.git/hooks/pre-commit\nnew file mode 100755\n--- /dev/null\n+++ b/.git/hooks/pre-commit\n@@ -0,0 +1 @@\n+bad\n";
    for text in [outside, hook] {
        std::fs::write(repository.patch(), text).unwrap();
        if let Ok(patch) = patches::read(&repository.path(), &repository.patch()) {
            assert!(patches::apply(&repository.path(), &patch).is_err());
        }
    }
    assert!(!repository.root.path().join("outside.txt").exists());
    assert!(!repository.git_dir().join("hooks/pre-commit").exists());
}

#[test]
fn other_files_are_not_patches() {
    let repository: Repository = Repository::new();
    std::fs::write(repository.patch(), "only some text\n").unwrap();
    assert!(patches::read(&repository.path(), &repository.patch()).is_err());
    assert!(patches::save_changes(&repository.path(), &["a.txt".into()], &repository.patch()).is_err());
}

#[test]
fn patches_are_named_after_their_commit() {
    assert_eq!(patches::suggested_name("feat(ui): été / \"hiver\""), "feat-ui-été-hiver.patch");
    assert_eq!(patches::suggested_name("***"), "changes.patch");
}
