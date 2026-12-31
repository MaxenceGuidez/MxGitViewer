//! Status read again only where the working tree changed. Whatever could make it differ from a complete read is left to
//! one: no result is given then.

use super::status::{self, ChangeKind, FileChange, Status};
use rustc_hash::FxHashMap;
use std::path::{Component, Path};

/// More paths than this are read faster all at once.
const LONGEST: usize = 64;
/// Characters of a command line, far below what Windows accepts.
const WIDEST: usize = 16 * 1024;

/// Files whose content decides about others.
const RULES: [&str; 3] = [".gitignore", ".gitattributes", ".gitmodules"];

/// Paths that changed on disk since the status was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    /// From the root of the repository. Tells whether what a directory holds came or went with it.
    paths: FxHashMap<String, bool>,
    /// Only a complete read can tell.
    is_everything: bool,
}

impl Touched {
    pub fn everything() -> Self {
        Self { paths: FxHashMap::default(), is_everything: true }
    }

    pub fn is_empty(&self) -> bool {
        !self.is_everything && self.paths.is_empty()
    }

    pub fn is_everything(&self) -> bool {
        self.is_everything
    }

    /// Adds a path of the working tree. `is_edit` when it was there before and still is, under the same name.
    pub fn add(&mut self, path: &Path, is_edit: bool) {
        if self.is_everything { return; }
        match name_of(path) {
            Some(name) => {
                let is_moved: &mut bool = self.paths.entry(name).or_default();
                *is_moved |= !is_edit;
            }
            // files of the root come with their own path
            None if is_edit && path.as_os_str().is_empty() => {}
            None => *self = Self::everything(),
        }
        if self.paths.len() > LONGEST {
            *self = Self::everything();
        }
    }

    pub fn merge(&mut self, other: Self) {
        if self.is_everything || other.is_everything {
            *self = Self::everything();
            return;
        }
        for (path, is_moved) in other.paths {
            *self.paths.entry(path).or_default() |= is_moved;
        }
        if self.paths.len() > LONGEST {
            *self = Self::everything();
        }
    }
}

/// Path as Git writes it, `None` when only a complete read tells what it means.
fn name_of(path: &Path) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for component in path.components() {
        let Component::Normal(part) = component else { return None };
        let part: &str = part.to_str()?;
        // Git and Windows do not agree on the case of other letters
        let is_clear: bool = part.is_ascii() && !is_short_name(part);
        if !is_clear || part.eq_ignore_ascii_case(".git") { return None; }
        parts.push(part);
    }
    let name: &str = parts.last()?;
    if RULES.iter().any(|rule| rule.eq_ignore_ascii_case(name)) { return None; }
    Some(parts.join("/"))
}

/// `PROGRA~1`, which Windows can give in place of the real name.
fn is_short_name(name: &str) -> bool {
    name.as_bytes().windows(2).any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

/// Updates a status known to be right before `touched` changed. `None` when it takes a complete read.
pub fn read(workdir: &Path, git_dir: &Path, known: &Status, touched: &Touched) -> Option<Status> {
    if touched.is_everything || known.is_ambiguous || workdir.join(".gitmodules").exists() { return None; }
    let mut paths: Vec<&str> = Vec::new();
    for (path, is_moved) in &touched.paths {
        if is_in_other_repository(workdir, path) { return None; }
        // told about because of what it holds, which has its own path
        if !is_moved && workdir.join(path).is_dir() { continue; }
        paths.push(path);
    }
    if paths.is_empty() { return Some(known.clone()); }
    // renames are found among all the files that came or went
    let moved = known.changes.iter().filter(|change| {
        matches!(change.kind, ChangeKind::Added | ChangeKind::Deleted | ChangeKind::Renamed)
    });
    paths.extend(moved.flat_map(FileChange::all_paths).map(String::as_str));
    if paths.iter().map(|path| path.len() + 20).sum::<usize>() > WIDEST { return None; }
    let status: Status = status::read_paths(workdir, git_dir, &paths).ok()?;
    if status.is_ambiguous { return None; }
    Some(merge(known, status, &paths))
}

/// Submodules and repositories inside this one count as a single path.
pub fn is_in_other_repository(workdir: &Path, path: &str) -> bool {
    let ends = path.match_indices('/').map(|(end, _)| end).chain([path.len()]);
    ends.into_iter().any(|end| workdir.join(&path[..end]).join(".git").exists())
}

fn merge(known: &Status, mut status: Status, paths: &[&str]) -> Status {
    let paths: Vec<String> = paths.iter().map(|path| path.to_ascii_lowercase()).collect();
    let is_read = |change: &FileChange| -> bool {
        let name: String = change.path.to_ascii_lowercase();
        paths.iter().any(|path| name.strip_prefix(path.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
    };
    let others = known.changes.iter().filter(|change| !is_read(change)).cloned();
    status.changes.extend(others);
    status.changes.sort_by(|left, right| left.path.cmp(&right.path));
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touched(paths: &[&str]) -> Touched {
        let mut touched: Touched = Touched::default();
        for path in paths {
            touched.add(Path::new(path), true);
        }
        touched
    }

    #[test]
    fn leaves_what_decides_about_other_files_to_a_complete_read() {
        for path in [".gitignore", "a/.gitattributes", ".gitmodules", "sub/.git/index", "été.txt", "PROGRA~1/a", "../a"] {
            assert!(touched(&["a.txt", path]).is_everything(), "{path}");
        }
        for path in ["a.txt", "a.txt~", "dir/.gitkeep", ".github/ci.yml"] {
            assert!(!touched(&[path]).is_everything(), "{path}");
        }
    }

    #[test]
    fn gives_up_when_too_much_changed() {
        let mut all: Touched = Touched::default();
        for index in 0..=LONGEST {
            let mut one: Touched = Touched::default();
            one.add(Path::new(&format!("{index}.txt")), true);
            assert!(!all.is_everything());
            all.merge(one);
        }
        assert!(all.is_everything());
    }

    #[test]
    fn root_itself_tells_nothing_new() {
        assert!(touched(&[""]).is_empty());
    }
}
