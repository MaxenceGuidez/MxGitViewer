//! JetBrains changelists, read from and written to `workspace.xml`.
//!
//! A running IDE keeps its lists in memory and overwrites the file, so edits
//! made while the project is open are queued and applied once it is closed.

mod ide;
mod workspace;

use crate::git::status::{ChangeKind, FileChange};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use workspace::{Changelist, ListedChange};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    Create { id: String, name: String },
    Rename { id: String, name: String },
    Delete { id: String },
    Activate { id: String },
    Move { change: ListedChange, list: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Lists come from an IDE project that is closed: edits are written at once.
    Ide,
    /// The IDE has the project open: edits wait until it is closed.
    IdeOpen,
    /// The repository has no IDE project.
    Own,
}

#[derive(Clone, Debug)]
pub struct Changelists {
    pub lists: Vec<Changelist>,
    pub source: Source,
    pub pending: usize,
}

impl Changelists {
    pub fn active(&self) -> Option<&Changelist> {
        self.lists.iter().find(|list| list.is_active).or(self.lists.first())
    }

    /// Index of the list holding a change; unknown changes go to the active one.
    pub fn list_of(&self, change: &FileChange) -> usize {
        self.lists
            .iter()
            .position(|list| list.changes.iter().any(|listed| listed.matches(change)))
            .or_else(|| self.lists.iter().position(|list| list.is_active))
            .unwrap_or(0)
    }
}

/// Changelists of one repository.
#[derive(Clone, Debug)]
pub struct Store {
    file: PathBuf,
    /// Project directory relative to the repository, empty when identical.
    prefix: String,
    project: Option<PathBuf>,
    journal: PathBuf,
}

impl Store {
    pub fn locate(workdir: &Path, git_dir: &Path) -> Self {
        let own: PathBuf = git_dir.join("mx-git-viewer");
        let journal: PathBuf = own.join("pending-changelists.json");
        match find_workspace(workdir) {
            Some((project, file)) => {
                let prefix: String = project
                    .strip_prefix(workdir)
                    .map(|prefix| prefix.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                Self { file, prefix, project: Some(project), journal }
            }
            None => Self { file: own.join("changelists.xml"), prefix: String::new(), project: None, journal },
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    fn source(&self) -> Source {
        match &self.project {
            Some(project) if ide::has_open(project) => Source::IdeOpen,
            Some(_) => Source::Ide,
            None => Source::Own,
        }
    }

    /// Reads the lists, applying queued edits as soon as the IDE allows it.
    pub fn read(&self) -> Result<Changelists> {
        let edits: Vec<Edit> = self.read_journal();
        let source: Source = self.source();
        if source != Source::IdeOpen && !edits.is_empty() {
            self.write(&edits)?;
            self.write_journal(&[])?;
            return Ok(Changelists { lists: self.read_file()?, source, pending: 0 });
        }
        let mut lists: Vec<Changelist> = self.read_file()?;
        apply(&mut lists, &edits);
        Ok(Changelists { lists, source, pending: edits.len() })
    }

    pub fn edit(&self, edits: &[Edit]) -> Result<Changelists> {
        let mut journal: Vec<Edit> = self.read_journal();
        journal.extend_from_slice(edits);
        self.write_journal(&journal)?;
        self.read()
    }

    /// Forgets queued moves of files that no longer have changes.
    pub fn prune(&self, changes: &[FileChange]) -> Result<()> {
        let mut journal: Vec<Edit> = self.read_journal();
        let count: usize = journal.len();
        journal.retain(|edit| match edit {
            Edit::Move { change: listed, .. } => changes.iter().any(|change| listed.matches(change)),
            _ => true,
        });
        if journal.len() != count {
            self.write_journal(&journal)?;
        }
        Ok(())
    }

    fn read_file(&self) -> Result<Vec<Changelist>> {
        let xml: String = match std::fs::read_to_string(&self.file) {
            Ok(xml) => xml,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.into()),
        };
        let mut lists: Vec<Changelist> = workspace::parse(&xml, &self.prefix)?;
        if lists.is_empty() {
            lists.push(Changelist::default_list());
        }
        Ok(lists)
    }

    fn write(&self, edits: &[Edit]) -> Result<()> {
        let xml: String = std::fs::read_to_string(&self.file).unwrap_or_default();
        let mut lists: Vec<Changelist> = self.read_file()?;
        apply(&mut lists, edits);
        let updated: String = workspace::replace_lists(&xml, &lists, &self.prefix)?;
        write_atomically(&self.file, updated.as_bytes())
    }

    fn read_journal(&self) -> Vec<Edit> {
        std::fs::read(&self.journal)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default()
    }

    fn write_journal(&self, edits: &[Edit]) -> Result<()> {
        if edits.is_empty() {
            return match std::fs::remove_file(&self.journal) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            };
        }
        write_atomically(&self.journal, &serde_json::to_vec(edits)?)
    }
}

pub fn create(name: &str) -> Edit {
    Edit::Create { id: uuid::Uuid::new_v4().to_string(), name: name.to_owned() }
}

fn apply(lists: &mut Vec<Changelist>, edits: &[Edit]) {
    for edit in edits {
        match edit {
            Edit::Create { id, name } => {
                let is_known: bool = lists.iter().any(|list| list.id == *id);
                if !is_known {
                    lists.push(Changelist {
                        id: id.clone(),
                        name: name.clone(),
                        comment: String::new(),
                        is_active: false,
                        changes: Vec::new(),
                    });
                }
            }
            Edit::Rename { id, name } => {
                if let Some(list) = lists.iter_mut().find(|list| list.id == *id) {
                    list.name.clone_from(name);
                }
            }
            Edit::Delete { id } => {
                if lists.len() == 1 { continue; }
                let Some(index) = lists.iter().position(|list| list.id == *id) else { continue };
                let removed: Changelist = lists.remove(index);
                if removed.is_active {
                    lists[0].is_active = true;
                }
                if let Some(active) = lists.iter_mut().find(|list| list.is_active) {
                    active.changes.extend(removed.changes);
                }
            }
            Edit::Activate { id } => {
                if !lists.iter().any(|list| list.id == *id) { continue; }
                for list in lists.iter_mut() {
                    list.is_active = list.id == *id;
                }
            }
            Edit::Move { change, list: target } => {
                if !lists.iter().any(|list| list.id == *target) { continue; }
                for list in lists.iter_mut() {
                    list.changes.retain(|listed| !listed.overlaps(change));
                    if list.id == *target {
                        list.changes.push(change.clone());
                    }
                }
            }
        }
    }
}

impl From<&FileChange> for ListedChange {
    fn from(change: &FileChange) -> Self {
        let path: Option<String> = Some(change.path.clone());
        match change.kind {
            ChangeKind::Added | ChangeKind::Untracked => Self { before: None, after: path },
            ChangeKind::Deleted => Self { before: path, after: None },
            ChangeKind::Renamed => Self { before: change.old_path.clone(), after: path },
            ChangeKind::Modified | ChangeKind::Conflicted => Self { before: path.clone(), after: path },
        }
    }
}

/// Finds the most recently used IDE project at the root or one level below.
fn find_workspace(workdir: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut projects: Vec<PathBuf> = vec![workdir.to_owned()];
    projects.extend(subdirectories(workdir));
    projects
        .into_iter()
        .flat_map(|project| {
            let idea: PathBuf = project.join(".idea");
            let mut files: Vec<PathBuf> = vec![idea.join("workspace.xml")];
            // Rider nests one directory per solution
            files.extend(subdirectories(&idea).map(|solution| solution.join(".idea").join("workspace.xml")));
            files.into_iter().map(move |file| (project.clone(), file))
        })
        .filter_map(|(project, file)| {
            let modified: std::time::SystemTime = file.metadata().ok()?.modified().ok()?;
            Some((modified, project, file))
        })
        .max_by_key(|(modified, _, _)| *modified)
        .map(|(_, project, file)| (project, file))
}

fn subdirectories(directory: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
}

pub(crate) fn write_atomically(path: &Path, content: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let directory: &Path = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)?;
    let mut file: tempfile::NamedTempFile = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(content)?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modified(path: &str) -> FileChange {
        FileChange { path: path.to_owned(), old_path: None, kind: ChangeKind::Modified }
    }

    #[test]
    fn edits_survive_a_round_trip_through_the_workspace_file() -> Result<()> {
        let root: tempfile::TempDir = tempfile::tempdir()?;
        let idea: PathBuf = root.path().join(".idea");
        std::fs::create_dir_all(&idea)?;
        let xml: &str = include_str!("../../tests/fixtures/workspace.xml");
        std::fs::write(idea.join("workspace.xml"), xml)?;
        let store: Store = Store::locate(root.path(), &root.path().join(".git"));

        let before: Changelists = store.read()?;
        assert_eq!(before.source, Source::Ide);
        assert_eq!(before.lists.len(), 2);
        assert_eq!(before.list_of(&modified("src/config.rs")), 0);

        let target: String = before.lists[1].id.clone();
        let change: ListedChange = ListedChange::from(&modified("src/config.rs"));
        let after: Changelists = store.edit(&[create("A & B"), Edit::Move { change, list: target }])?;
        assert_eq!(after.pending, 0);
        assert_eq!(after.list_of(&modified("src/config.rs")), 1);
        assert_eq!(after.list_of(&modified("unknown.rs")), 0);
        assert_eq!(after.lists[2].name, "A & B");

        let written: String = std::fs::read_to_string(idea.join("workspace.xml"))?;
        let tail = |xml: &str| xml[xml.find("<option name=\"SHOW_DIALOG\"").unwrap()..].to_owned();
        assert_eq!(tail(&written), tail(xml));
        Ok(())
    }

    #[test]
    fn deleting_the_active_list_keeps_its_changes() {
        let mut lists: Vec<Changelist> = vec![Changelist::default_list()];
        apply(&mut lists, &[
            Edit::Create { id: "b".into(), name: "B".into() },
            Edit::Activate { id: "b".into() },
            Edit::Move { change: ListedChange::from(&modified("x")), list: "b".into() },
            Edit::Delete { id: "b".into() },
        ]);
        assert_eq!(lists.len(), 1);
        assert!(lists[0].is_active);
        assert_eq!(lists[0].changes.len(), 1);
    }

    #[test]
    fn repositories_without_an_ide_get_their_own_file() -> Result<()> {
        let root: tempfile::TempDir = tempfile::tempdir()?;
        let store: Store = Store::locate(root.path(), &root.path().join(".git"));
        let lists: Changelists = store.edit(&[create("Later")])?;
        assert_eq!(lists.source, Source::Own);
        assert_eq!(store.read()?.lists.len(), 2);
        Ok(())
    }
}
