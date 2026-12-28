//! JetBrains changelists, read from and written to `workspace.xml`.
//!
//! A running IDE keeps its lists in memory and overwrites the file, so edits
//! made while the project is open are queued and applied once it is closed,
//! unless the plugin of the IDE takes them.

mod ide;
pub mod live;
mod workspace;

use crate::git::status::{ChangeKind, FileChange};
use anyhow::Result;
use live::{Link, Live, Request};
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
    /// The plugin of a running IDE answers: edits reach it at once.
    Linked,
    /// The repository has no IDE project.
    Own,
}

#[derive(Clone, Debug)]
pub struct Changelists {
    pub lists: Vec<Changelist>,
    pub source: Source,
    pub pending: usize,
    /// Set when the source is `Linked`.
    pub live: Option<Live>,
}

impl Changelists {
    pub fn active(&self) -> Option<&Changelist> {
        self.lists.iter().find(|list| list.is_active).or(self.lists.first())
    }

    /// Index of the list holding a change; unknown changes go to the active one.
    ///
    /// An IDE can put the blocks of a file in several lists: the active one comes first.
    pub fn list_of(&self, change: &FileChange) -> usize {
        let holds = |list: &Changelist| list.changes.iter().any(|listed| listed.matches(change));
        self.lists
            .iter()
            .position(|list| list.is_active && holds(list))
            .or_else(|| self.lists.iter().position(holds))
            .or_else(|| self.lists.iter().position(|list| list.is_active))
            .unwrap_or(0)
    }

    /// Edits that write down which changes are in the active list only because no other one has them.
    ///
    /// Without them, making another list active would move these changes along.
    pub fn settle(&self, changes: &[FileChange]) -> Vec<Edit> {
        let Some(active) = self.active() else { return Vec::new() };
        let is_listed = |change: &FileChange| {
            self.lists.iter().any(|list| list.changes.iter().any(|listed| listed.matches(change)))
        };
        changes
            .iter()
            .filter(|change| change.kind != ChangeKind::Untracked && !is_listed(change))
            .map(|change| Edit::Move { change: ListedChange::from(change), list: active.id.clone() })
            .collect()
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
    /// Order of the lists on screen. An IDE sorts its own by name and keeps no other order.
    order: PathBuf,
    link: Link,
}

impl Store {
    /// Linked working trees share `common_dir`, each one has its own `git_dir`.
    pub fn locate(workdir: &Path, git_dir: &Path, common_dir: &Path) -> Self {
        let own: PathBuf = crate::git::storage_in(common_dir);
        let link: Link = Link::in_storage(&crate::git::storage_in(git_dir));
        let journal: PathBuf = own.join("pending-changelists.json");
        let order: PathBuf = own.join("changelist-order.json");
        match find_workspace(workdir) {
            Some((project, file)) => {
                let prefix: String = project
                    .strip_prefix(workdir)
                    .map(|prefix| prefix.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                Self { file, prefix, project: Some(project), journal, order, link }
            }
            None => {
                let file: PathBuf = own.join("changelists.xml");
                Self { file, prefix: String::new(), project: None, journal, order, link }
            }
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn link(&self) -> &Link {
        &self.link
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
        let mut edits: Vec<Edit> = self.read_journal();
        if let Some((mut lists, waiting, live)) = self.link.read() {
            apply(&mut lists, &waiting);
            if !edits.is_empty() {
                self.link.send(&Request { edits: edits.clone(), lines: Vec::new() })?;
                self.write_journal(&[])?;
                apply(&mut lists, &edits);
            }
            return Ok(Changelists { lists: self.sorted(lists), source: Source::Linked, pending: 0, live: Some(live) });
        }
        let left: Vec<Edit> = self.link.take_back()?;
        if !left.is_empty() {
            edits.extend(left);
            self.write_journal(&edits)?;
        }
        let source: Source = self.source();
        if source != Source::IdeOpen && !edits.is_empty() {
            self.write(&edits)?;
            self.write_journal(&[])?;
            return Ok(Changelists { lists: self.sorted(self.read_file()?), source, pending: 0, live: None });
        }
        let mut lists: Vec<Changelist> = self.read_file()?;
        apply(&mut lists, &edits);
        let lists: Vec<Changelist> = self.sorted(lists);
        Ok(Changelists { lists, source, pending: edits.len(), live: None })
    }

    pub fn edit(&self, edits: &[Edit]) -> Result<Changelists> {
        // read() hands the journal over to the plugin when there is one
        let mut journal: Vec<Edit> = self.read_journal();
        journal.extend_from_slice(edits);
        self.write_journal(&journal)?;
        self.read()
    }

    /// Lists that were never moved stay after the others.
    fn sorted(&self, mut lists: Vec<Changelist>) -> Vec<Changelist> {
        let order: Vec<String> =
            std::fs::read(&self.order).ok().and_then(|json| serde_json::from_slice(&json).ok()).unwrap_or_default();
        lists.sort_by_key(|list| order.iter().position(|id| *id == list.id).unwrap_or(usize::MAX));
        lists
    }

    pub fn reorder(&self, ids: &[String]) -> Result<Changelists> {
        write_atomically(&self.order, &serde_json::to_vec(ids)?)?;
        self.read()
    }

    /// Forgets files that no longer have changes, so that the next ones go to the active list.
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
        // an IDE takes care of its own file
        if self.project.is_some() { return Ok(()); }
        let mut lists: Vec<Changelist> = self.read_file()?;
        let mut has_changed: bool = false;
        for list in &mut lists {
            let count: usize = list.changes.len();
            list.changes.retain(|listed| changes.iter().any(|change| listed.matches(change)));
            has_changed |= list.changes.len() != count;
        }
        if has_changed { self.write_lists(&lists) } else { Ok(()) }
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
        let mut lists: Vec<Changelist> = self.read_file()?;
        apply(&mut lists, edits);
        self.write_lists(&lists)
    }

    fn write_lists(&self, lists: &[Changelist]) -> Result<()> {
        let xml: String = std::fs::read_to_string(&self.file).unwrap_or_default();
        let updated: String = workspace::replace_lists(&xml, lists, &self.prefix)?;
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

    fn locate(root: &Path) -> Store {
        let git_dir: PathBuf = root.join(".git");
        Store::locate(root, &git_dir, &git_dir)
    }

    #[test]
    fn edits_survive_a_round_trip_through_the_workspace_file() -> Result<()> {
        let root: tempfile::TempDir = tempfile::tempdir()?;
        let idea: PathBuf = root.path().join(".idea");
        std::fs::create_dir_all(&idea)?;
        let xml: &str = include_str!("../../tests/fixtures/workspace.xml");
        std::fs::write(idea.join("workspace.xml"), xml)?;
        let store: Store = locate(root.path());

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
        let store: Store = locate(root.path());
        let lists: Changelists = store.edit(&[create("Later")])?;
        assert_eq!(lists.source, Source::Own);
        assert_eq!(store.read()?.lists.len(), 2);

        let ids: Vec<String> = lists.lists.iter().rev().map(|list| list.id.clone()).collect();
        assert_eq!(store.reorder(&ids)?.lists[0].name, "Later");
        let names = |lists: Changelists| lists.lists.into_iter().map(|list| list.name).collect::<Vec<String>>();
        assert_eq!(names(store.edit(&[create("Last")])?), ["Later", "Changes", "Last"]);
        Ok(())
    }

    #[test]
    fn edits_go_through_the_plugin_while_it_answers() -> Result<()> {
        let root: tempfile::TempDir = tempfile::tempdir()?;
        let store: Store = locate(root.path());
        store.link().prepare()?;
        let directory: PathBuf = root.path().join(".git/mx-git-viewer/ide");
        let state: &str = r#"{"version":1,"ide":"WebStorm","lists":[
            {"id":"a","name":"Changes","comment":"","is_active":false,"changes":[{"before":"x","after":"x"}]},
            {"id":"b","name":"Later","comment":"","is_active":true,"changes":[{"before":"x","after":"x"}]}
        ],"lines":[{"path":"x","lines":{"Except":{"text":"0","removed":[1],"added":[2,3]}}},{"path":"y","lines":"All"}],"has_files":true}"#;
        std::fs::write(directory.join("state.json"), state)?;
        assert_eq!(store.read()?.source, Source::Own);

        let lock: std::fs::File = std::fs::File::create(directory.join("lock"))?;
        lock.lock()?;
        let lists: Changelists = store.read()?;
        assert_eq!((lists.source, lists.list_of(&modified("x"))), (Source::Linked, 1));
        let live: Live = lists.live.unwrap();
        assert_eq!((live.lines.len(), live.has_files), (2, true));
        let sent: Changelists = store.edit(&[Edit::Rename { id: "b".into(), name: "Now".into() }])?;
        assert_eq!((sent.lists[1].name.as_str(), sent.pending), ("Now", 0));
        assert_eq!(store.read()?.live.unwrap().waiting.len(), 1);

        // the IDE closed before it took the edit
        drop(lock);
        store.edit(&[])?;
        assert!(store.link().take_back()?.is_empty());
        Ok(())
    }

    #[test]
    fn changes_stay_in_their_list_when_another_one_becomes_active() -> Result<()> {
        let root: tempfile::TempDir = tempfile::tempdir()?;
        let store: Store = locate(root.path());
        let lists: Changelists = store.edit(&[create("Later")])?;
        let mut edits: Vec<Edit> = lists.settle(&[modified("a.rs")]);
        edits.push(Edit::Activate { id: lists.lists[1].id.clone() });
        let lists: Changelists = store.edit(&edits)?;
        assert_eq!((lists.list_of(&modified("a.rs")), lists.list_of(&modified("b.rs"))), (0, 1));

        // committed, then changed again
        store.prune(&[modified("b.rs")])?;
        assert_eq!(store.read()?.list_of(&modified("a.rs")), 1);
        Ok(())
    }
}
