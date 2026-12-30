//! Makes an application crash in every way, and reads what it could still write.

use anyhow::{Context as _, Result};
use mx_git_viewer::logs::{self, Day, Kind};
use std::path::Path;
use std::process::Command;

const FOLDER: &str = "MX_LOGS_FOLDER";
const END: &str = "MX_LOGS_END";

/// The application that crashes: this test, run by the others in a process of its own.
#[test]
#[ignore = "run by the others"]
fn application() {
    let folder: String = std::env::var(FOLDER).expect("only run by the others");
    let has_crashed: bool = futures::executor::block_on(logs::start(Path::new(&folder).into())).unwrap_or_default();
    std::fs::write(Path::new(&folder).join("has-crashed"), has_crashed.to_string()).expect("a folder");
    logs::action("Last action");
    match std::env::var(END).as_deref() {
        Ok("panic") => {
            let _ = std::panic::catch_unwind(|| panic!("password=hunter2 is wrong"));
            std::process::abort();
        }
        Ok("damaged") => {
            let _ = std::panic::catch_unwind(|| logs::expect_panics(|| panic!("bad picture")));
            logs::end();
        }
        Ok("overflow") => {
            println!("{}", overflow(1));
        }
        #[cfg(windows)]
        Ok("memory") => {
            use windows_sys::Win32::System::Diagnostics::Debug::RaiseException;
            // SAFETY: nothing runs after it
            unsafe { RaiseException(0xc000_0005, 0, 0, std::ptr::null()) };
        }
        Ok("killed") => {
            logs::flush();
            std::process::abort();
        }
        _ => logs::end(),
    }
}

#[allow(unconditional_recursion)]
fn overflow(depth: u64) -> u64 {
    let block: [u64; 64] = std::hint::black_box([depth; 64]);
    overflow(depth + 1) + block[depth as usize % 64]
}

/// Runs the application until its end. Returns whether it saw that the one before had crashed.
fn run(folder: &Path, end: &str) -> Result<bool> {
    Command::new(std::env::current_exe()?)
        .args(["application", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env(FOLDER, folder)
        .env(END, end)
        .output()?;
    Ok(std::fs::read_to_string(folder.join("has-crashed"))? == "true")
}

fn read(folder: &Path) -> Result<Day> {
    Ok(Day::read(folder, *logs::days(folder).first().context("a file")?))
}

/// Text of the first entry of a kind.
fn text(day: &Day, kind: Kind) -> String {
    let line: Option<usize> = day.lines.iter().position(|line| line.kind == kind);
    line.map(|line| day.copy(day.entry(line))).unwrap_or_default()
}

#[test]
fn a_session_that_ends_well_is_not_a_crash() -> Result<()> {
    let folder: tempfile::TempDir = tempfile::tempdir()?;
    assert!(!run(folder.path(), "")?);
    assert!(!run(folder.path(), "damaged")?);
    assert!(!run(folder.path(), "")?);
    let day: Day = read(folder.path())?;
    assert_eq!([Kind::Start, Kind::Action, Kind::Warning, Kind::Crash].map(|kind| day.count(kind)), [3, 3, 1, 0]);
    assert!(text(&day, Kind::Warning).contains("bad picture"));
    assert!(day.text(day.lines.len() - 1).contains("Closed"));
    Ok(())
}

#[test]
fn a_panic_is_written_with_its_place() -> Result<()> {
    let folder: tempfile::TempDir = tempfile::tempdir()?;
    run(folder.path(), "panic")?;
    let day: Day = read(folder.path())?;
    let crash: String = text(&day, Kind::Crash);
    assert!(crash.contains("Panic at tests\\logs.rs:") || crash.contains("Panic at tests/logs.rs:"), "{crash}");
    assert!(crash.contains("password=••• is wrong") && crash.lines().count() > 5, "{crash}");
    // after what led to it
    let place = |kind: Kind| day.lines.iter().position(|line| line.kind == kind);
    assert!(place(Kind::Action) < place(Kind::Crash));
    assert!(run(folder.path(), "")?);
    assert!(!run(folder.path(), "")?);
    Ok(())
}

#[test]
fn a_session_that_is_killed_is_told_by_the_next_one() -> Result<()> {
    let folder: tempfile::TempDir = tempfile::tempdir()?;
    run(folder.path(), "killed")?;
    assert_eq!(read(folder.path())?.count(Kind::Crash), 0);
    assert!(run(folder.path(), "")?);
    assert!(text(&read(folder.path())?, Kind::Crash).contains("closed unexpectedly"));
    Ok(())
}

#[cfg(windows)]
#[test]
fn what_windows_stops_is_written_too() -> Result<()> {
    for (end, name) in [("memory", "access violation 0xc0000005 at"), ("overflow", "stack overflow 0xc00000fd at")] {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        run(folder.path(), end)?;
        let crash: String = text(&read(folder.path())?, Kind::Crash);
        assert!(crash.contains(name) && crash.contains("+0x"), "{end}: {crash}");
        assert!(run(folder.path(), "")?);
    }
    Ok(())
}
