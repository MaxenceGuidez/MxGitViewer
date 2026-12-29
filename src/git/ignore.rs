use super::command;
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};

/// Adds paths to the `.gitignore` of the repository, and stops following the ones of `unfollowed`, which Git would not
/// ignore otherwise. They stay on the disk.
pub fn ignore(workdir: &Path, paths: &[String], unfollowed: &[String]) -> Result<()> {
    let file: PathBuf = workdir.join(".gitignore");
    let content: Vec<u8> = match std::fs::read(&file) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error).context("Cannot read .gitignore"),
    };
    let added: Vec<u8> = with_paths(&content, paths);
    if added != content {
        std::fs::write(&file, added).context("Cannot write .gitignore")?;
    }
    command::run_on_paths(workdir, &["rm", "--cached", "--quiet", "--force", "--ignore-unmatch"], unfollowed)
}

/// Content of a `.gitignore` with more paths. What was there stays byte for byte, whatever its encoding.
fn with_paths(content: &[u8], paths: &[String]) -> Vec<u8> {
    let ending: &str = if content.windows(2).any(|bytes| bytes == b"\r\n") { "\r\n" } else { "\n" };
    let mut added: Vec<u8> = content.to_vec();
    for pattern in paths.iter().map(|path| pattern_of(path)) {
        if content.split(|byte| *byte == b'\n').any(|line| line.trim_ascii_end() == pattern.as_bytes()) { continue; }
        if !added.is_empty() && !added.ends_with(b"\n") {
            added.extend_from_slice(ending.as_bytes());
        }
        added.extend_from_slice(pattern.as_bytes());
        added.extend_from_slice(ending.as_bytes());
    }
    added
}

/// Pattern that only matches this path, from the root of the repository.
fn pattern_of(path: &str) -> String {
    let mut pattern: String = String::from("/");
    for letter in path.chars() {
        if matches!(letter, '*' | '?' | '[' | '\\') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(content: &[u8], paths: &[&str]) -> Vec<u8> {
        with_paths(content, &paths.iter().map(|path| (*path).to_owned()).collect::<Vec<String>>())
    }

    #[test]
    fn paths_go_at_the_end_once() {
        assert_eq!(with(b"", &["a.txt", "inner/"]), b"/a.txt\n/inner/\n");
        assert_eq!(with(b"*.log", &["a.txt"]), b"*.log\n/a.txt\n");
        assert_eq!(with(b"*.log\r\n/a.txt\r\n", &["a.txt", "b.txt"]), b"*.log\r\n/a.txt\r\n/b.txt\r\n");
        assert_eq!(with(b"# caf\xe9\n", &["a.txt"]), b"# caf\xe9\n/a.txt\n");
    }

    #[test]
    fn names_are_not_patterns() {
        assert_eq!(pattern_of("app/[id]/page.tsx"), "/app/\\[id]/page.tsx");
        assert_eq!(pattern_of("#notes!"), "/#notes!");
    }
}
