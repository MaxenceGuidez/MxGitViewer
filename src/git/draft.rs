//! Message of the next commit, kept while it is not made.

use super::storage_in;
use anyhow::Result;
use std::path::{Path, PathBuf};

fn file(git_dir: &Path) -> PathBuf {
    storage_in(git_dir).join("draft.txt")
}

pub fn read(git_dir: &Path) -> String {
    std::fs::read_to_string(file(git_dir)).unwrap_or_default()
}

pub fn write(git_dir: &Path, message: &str) -> Result<()> {
    let file: PathBuf = file(git_dir);
    if message.trim().is_empty() {
        if file.exists() {
            std::fs::remove_file(file)?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(storage_in(git_dir))?;
    Ok(std::fs::write(file, message)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_kept_until_it_is_empty() {
        let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
        assert_eq!(read(folder.path()), "");
        write(folder.path(), "").unwrap();
        assert!(!storage_in(folder.path()).exists());
        write(folder.path(), "feat: été\n\nbody ").unwrap();
        assert_eq!(read(folder.path()), "feat: été\n\nbody ");
        write(folder.path(), " \n").unwrap();
        assert!(!file(folder.path()).exists());
    }
}
