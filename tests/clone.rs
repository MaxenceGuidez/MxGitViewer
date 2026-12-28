use anyhow::Result;
use mx_git_viewer::git::{clone, command};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

#[test]
fn clones_into_a_new_folder_and_refuses_a_used_one() -> Result<()> {
    let root: tempfile::TempDir = tempfile::tempdir()?;
    let source: PathBuf = root.path().join("source");
    std::fs::create_dir(&source)?;
    command::run(&source, &["init", "--quiet"])?;
    std::fs::write(source.join("a.txt"), "one\n")?;
    command::run(&source, &["add", "a.txt"])?;
    command::run(&source, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "-m", "one"])?;

    let url: String = source.to_string_lossy().into_owned();
    let target: PathBuf = root.path().join("copy");
    let progress: RefCell<Vec<String>> = RefCell::default();
    clone::clone(&url, &target, &AtomicBool::new(false), |line| progress.borrow_mut().push(line))?;
    assert!(target.join("a.txt").exists());
    assert!(!progress.borrow().is_empty());

    let error: String = clone::clone(&url, &target, &AtomicBool::new(false), drop).unwrap_err().to_string();
    assert!(error.contains("not empty"), "{error}");

    let missing: String = root.path().join("missing").to_string_lossy().into_owned();
    let error: String =
        clone::clone(&missing, &root.path().join("other"), &AtomicBool::new(false), drop).unwrap_err().to_string();
    assert!(error.contains("does not appear to be a git repository"), "{error}");

    let cancelled: PathBuf = root.path().join("cancelled");
    assert!(clone::clone(&url, &cancelled, &AtomicBool::new(true), drop).is_err());
    assert!(!cancelled.exists());
    Ok(())
}
