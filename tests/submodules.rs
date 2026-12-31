use anyhow::Result;
use mx_git_viewer::git::explain::Problem;
use mx_git_viewer::git::push::{self, Destination};
use mx_git_viewer::git::status::{FileChange, Status};
use mx_git_viewer::git::{clone, command, files, status, submodules};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::AtomicBool;

const MODULE: &str = "vendor/lib";

/// A server with a repository, and the one that it follows.
struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Result<Self> {
        static ALLOW: Once = Once::new();
        ALLOW.call_once(|| {
            // SAFETY: every test goes through here before it starts anything
            unsafe {
                // git refuses submodules that are folders of this computer
                std::env::set_var("GIT_CONFIG_COUNT", "3");
                std::env::set_var("GIT_CONFIG_KEY_0", "protocol.file.allow");
                std::env::set_var("GIT_CONFIG_VALUE_0", "always");
                std::env::set_var("GIT_CONFIG_KEY_1", "user.name");
                std::env::set_var("GIT_CONFIG_VALUE_1", "Test");
                std::env::set_var("GIT_CONFIG_KEY_2", "user.email");
                std::env::set_var("GIT_CONFIG_VALUE_2", "test@example.com");
            }
        });
        let fixture: Self = Self { root: tempfile::tempdir()? };
        for name in ["lib", "app"] {
            std::fs::create_dir(fixture.path(name))?;
            command::run(&fixture.path(name), &["init", "--quiet", "--initial-branch=main"])?;
            // what is cloned from a folder is pushed there too
            command::run(&fixture.path(name), &["config", "receive.denyCurrentBranch", "ignore"])?;
            write_and_commit(&fixture.path(name), "one")?;
        }
        let app: PathBuf = fixture.path("app");
        command::run(&app, &["submodule", "--quiet", "add", "../lib", MODULE])?;
        command::run(&app, &["commit", "--quiet", "-m", "Add the library"])?;
        Ok(fixture)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Moves the library of the server to a new commit, and the application with it.
    fn update_library(&self, text: &str) -> Result<()> {
        let app: PathBuf = self.path("app");
        write_and_commit(&app.join(MODULE), text)?;
        command::run(&app, &["commit", "--quiet", "--message", text, "--only", "--", MODULE]).map(drop)
    }
}

fn write_and_commit(repository: &Path, text: &str) -> Result<()> {
    std::fs::write(repository.join("a.txt"), text)?;
    command::run(repository, &["add", "a.txt"])?;
    command::run(repository, &["commit", "--quiet", "-m", text]).map(drop)
}

fn changes(repository: &Path) -> Result<Vec<FileChange>> {
    let status: Status = status::read(repository, &repository.join(".git"))?;
    Ok(status.changes)
}

fn text(repository: &Path) -> String {
    std::fs::read_to_string(repository.join(MODULE).join("a.txt")).unwrap_or_default()
}

fn copy_of(fixture: &Fixture) -> Result<PathBuf> {
    let (source, copy): (PathBuf, PathBuf) = (fixture.path("app"), fixture.path("copy"));
    clone::clone(&source.to_string_lossy(), &copy, &AtomicBool::new(false), drop)?;
    Ok(copy)
}

#[test]
fn a_clone_has_its_submodules() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    let copy: PathBuf = copy_of(&fixture)?;
    assert_eq!(text(&copy), "one");
    assert!(submodules::missing(&copy).is_empty() && changes(&copy)?.is_empty());
    std::fs::write(copy.join(MODULE).join("new.txt"), "")?;
    assert_eq!(files::read_files(&copy)?, [".gitmodules", "a.txt", "vendor/lib/a.txt", "vendor/lib/new.txt"]);
    // each one ignores its own files
    std::fs::write(copy.join(".git/info/exclude"), "/built/\n")?;
    std::fs::create_dir(copy.join("built"))?;
    std::fs::write(copy.join("built/app.txt"), "")?;
    std::fs::write(copy.join(MODULE).join(".gitignore"), "new.txt\n")?;
    assert_eq!(files::read_ignored_files(&copy)?, ["built/app.txt", "vendor/lib/new.txt"]);
    assert!(!files::read_files(&copy)?.iter().any(|path| path.ends_with("app.txt") || path.ends_with("new.txt")));
    Ok(())
}

#[test]
fn a_clone_works_without_the_submodules_that_are_gone() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    std::fs::rename(fixture.path("lib"), fixture.path("elsewhere"))?;
    let copy: PathBuf = copy_of(&fixture)?;
    assert!(copy.join("a.txt").exists());
    assert_eq!(submodules::missing(&copy), [MODULE]);
    std::fs::rename(fixture.path("elsewhere"), fixture.path("lib"))?;
    submodules::download(&copy, &[MODULE.to_owned()])?;
    assert!(submodules::missing(&copy).is_empty());
    Ok(())
}

#[test]
fn submodules_follow_the_branch() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    let copy: PathBuf = copy_of(&fixture)?;
    fixture.update_library("two")?;
    // the commit has to be where the submodule comes from
    command::run(&fixture.path("app").join(MODULE), &["push", "--quiet", "origin", "HEAD:refs/heads/next"])?;
    submodules::moving_along(&copy, || command::run(&copy, &["pull", "--quiet"]))?;
    assert_eq!(text(&copy), "two");
    submodules::moving_along(&copy, || command::run(&copy, &["reset", "--quiet", "--hard", "HEAD~1"]))?;
    assert_eq!(text(&copy), "one");
    assert!(changes(&copy)?.is_empty());

    // the user is the one who moved this one
    command::run(&copy.join(MODULE), &["checkout", "--quiet", "origin/next"])?;
    submodules::moving_along(&copy, || command::run(&copy, &["checkout", "--quiet", "-b", "other"]))?;
    assert_eq!(text(&copy), "two");
    Ok(())
}

#[test]
fn only_a_new_commit_can_be_committed() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    let app: PathBuf = fixture.path("app");
    std::fs::write(app.join(MODULE).join("a.txt"), "edited")?;
    let found: Vec<FileChange> = changes(&app)?;
    assert!(found.len() == 1 && found[0].path == MODULE && !found[0].is_committable(), "{found:?}");
    write_and_commit(&app.join(MODULE), "two")?;
    assert!(changes(&app)?[0].is_committable());

    // the files that nobody committed survive
    std::fs::write(app.join(MODULE).join("b.txt"), "new")?;
    submodules::put_back(&app, &[MODULE.to_owned()])?;
    assert_eq!(text(&app), "one");
    assert!(app.join(MODULE).join("b.txt").exists() && !changes(&app)?[0].is_committable());
    Ok(())
}

#[test]
fn a_push_waits_for_its_submodules() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    let copy: PathBuf = copy_of(&fixture)?;
    let place: Destination = Destination { remote: "origin".into(), branch: "main".into(), is_new: false, becomes_upstream: false };
    let send = || push::send(&copy, "origin", Some(("main", &place)), &[]);
    write_and_commit(&copy.join(MODULE), "two")?;
    command::run(&copy, &["commit", "--quiet", "--message", "two", "--only", "--", MODULE])?;
    let error: String = send().unwrap_err().to_string();
    assert_eq!(Problem::of(&error), Some(Problem::Submodule(MODULE.to_owned())), "{error}");
    command::run(&copy.join(MODULE), &["push", "--quiet", "origin", "HEAD:refs/heads/next"])?;
    send()
}

#[test]
fn a_change_tells_its_commits() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    let module: PathBuf = fixture.path("app").join(MODULE);
    let id = || command::run(&module, &["rev-parse", "HEAD"]).map(|id| format!("Subproject commit {id}"));
    let before: String = id()?;
    fixture.update_library("two")?;
    fixture.update_library("three")?;
    let after: String = id()? + "-dirty\n";
    let titles = |before: Option<&str>, after: Option<&str>| -> Option<[Option<String>; 2]> {
        let titles = |text: String| text.lines().map(|line| line.split("  ").nth(1).unwrap_or(line)).collect::<Vec<&str>>().join(" ");
        submodules::commits(&module, before, after).map(|sides| sides.map(|side| side.map(titles)))
    };
    assert_eq!(titles(Some(&before), Some(&after)), Some([Some("one".into()), Some("three two one".into())]));
    assert_eq!(titles(Some(&after), Some(&before)), Some([Some("three two one".into()), Some("one".into())]));
    assert_eq!(titles(None, Some(&before)), Some([None, Some("one".into())]));
    let unknown: String = format!("Subproject commit {}", "1".repeat(40));
    assert_eq!(titles(Some(&before), Some(&unknown)), None);
    assert_eq!(submodules::commits(&fixture.path("app").join("vendor"), Some(&before), None), None);
    Ok(())
}

#[test]
fn a_path_tells_which_of_its_folders_are_repositories() -> Result<()> {
    let fixture: Fixture = Fixture::new()?;
    let app: PathBuf = fixture.path("app");
    let found = |base: &Path, path: &str| -> Vec<String> {
        files::repositories_along(base, path).into_iter().map(|end| path[..end].to_owned()).collect()
    };
    assert_eq!(found(&app, "vendor/lib/a.txt"), ["vendor/lib/"]);
    assert_eq!(found(&app, MODULE), [MODULE]);
    assert!(found(&app, "a.txt").is_empty());
    // from outside of the repository, with both of them on the way
    let whole: String = app.join("vendor/lib/a.txt").display().to_string().replace('\\', "/");
    let root: String = app.display().to_string().replace('\\', "/");
    let along: Vec<String> = found(&fixture.path("lib"), &whole);
    assert!(along.ends_with(&[format!("{root}/"), format!("{root}/vendor/lib/")]));
    Ok(())
}
