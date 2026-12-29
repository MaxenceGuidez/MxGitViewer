use super::diff::DiffSource;
use super::status::{ChangeKind, FileChange};
use anyhow::{Context as _, Result, bail, ensure};
use gix::ObjectId;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const POINTER_START: &[u8] = b"version https://git-lfs.github.com/spec/";
const MAX_POINTER_SIZE: usize = 1024;
const MAX_SIZE: u64 = 512 * 1024 * 1024;

/// Where a version of a file is. Two equal ones have the same content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Version {
    Blob(ObjectId),
    Disk { path: PathBuf, modified: Option<SystemTime>, size: u64 },
}

impl Version {
    /// File of the working tree, unless it is not there.
    pub fn on_disk(workdir: &Path, path: &str) -> Option<Self> {
        let path: PathBuf = workdir.join(path);
        let metadata: std::fs::Metadata = path.metadata().ok().filter(std::fs::Metadata::is_file)?;
        Some(Self::Disk { path, modified: metadata.modified().ok(), size: metadata.len() })
    }

    /// Whole content, the actual one when Git LFS keeps it apart.
    pub fn read(&self, workdir: &Path) -> Result<Vec<u8>> {
        let content: Vec<u8> = match self {
            Self::Blob(id) => {
                let repo: gix::Repository = gix::open(workdir)?;
                ensure!(repo.find_header(*id)?.size() <= MAX_SIZE, "File is too large to display");
                repo.find_object(*id)?.detach().data
            }
            Self::Disk { path, size, .. } => {
                ensure!(*size <= MAX_SIZE, "File is too large to display");
                std::fs::read(path)?
            }
        };
        let Some((id, _)) = pointer_target(&content) else { return Ok(content) };
        let stored: PathBuf =
            gix::open(workdir)?.common_dir().join("lfs/objects").join(&id[..2]).join(&id[2..4]).join(id);
        let size: u64 = stored.metadata().ok().context("Git LFS did not download this version")?.len();
        ensure!(size <= MAX_SIZE, "File is too large to display");
        Ok(std::fs::read(stored)?)
    }

    /// Size of the whole content, even when Git LFS did not download it.
    pub fn weight(&self, workdir: &Path) -> Result<u64> {
        let id: &ObjectId = match self {
            Self::Blob(id) => id,
            Self::Disk { size, .. } => return Ok(*size),
        };
        let repo: gix::Repository = gix::open(workdir)?;
        let size: u64 = repo.find_header(*id)?.size();
        if size > MAX_POINTER_SIZE as u64 { return Ok(size); }
        Ok(pointer_target(&repo.find_object(*id)?.data).map_or(size, |(_, size)| size))
    }
}

/// Identifier and size of the content that a pointer of Git LFS stands for.
fn pointer_target(content: &[u8]) -> Option<(&str, u64)> {
    if content.len() > MAX_POINTER_SIZE || !content.starts_with(POINTER_START) { return None; }
    let field = |name: &str| std::str::from_utf8(content).ok()?.lines().find_map(|line| line.strip_prefix(name));
    let id: &str = field("oid sha256:")?;
    let size: u64 = field("size ")?.trim().parse().ok()?;
    // it becomes a path
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some((id, size))
}

fn committed(repo: &gix::Repository, commit: ObjectId, path: &str) -> Result<Option<Version>> {
    let entry: Option<gix::object::tree::Entry<'_>> = repo.find_commit(commit)?.tree()?.lookup_entry_by_path(path)?;
    Ok(entry.filter(|entry| entry.mode().is_blob()).map(|entry| Version::Blob(entry.object_id())))
}

/// File as it was in a commit, or as it is in the working tree.
pub fn version_at(workdir: &Path, commit: Option<ObjectId>, path: &str) -> Result<Option<Version>> {
    let Some(commit) = commit else { return Ok(Version::on_disk(workdir, path)) };
    committed(&gix::open(workdir)?, commit, path)
}

/// Commits that both sides of a change come from. The working tree is none.
pub fn commits(workdir: &Path, source: &DiffSource) -> Result<[Option<ObjectId>; 2]> {
    Ok(match source {
        DiffSource::Worktree => [gix::open(workdir)?.head_id().ok().map(gix::Id::detach), None],
        DiffSource::Commit { id, parent } => [*parent, Some(*id)],
    })
}

/// Versions of a file before and after a change. A side without the file is empty.
pub fn versions(workdir: &Path, source: &DiffSource, change: &FileChange) -> Result<[Option<Version>; 2]> {
    let repo: gix::Repository = gix::open(workdir)?;
    let committed = |commit: ObjectId, path: &str| committed(&repo, commit, path);
    let old_path: &str = change.old_path.as_ref().unwrap_or(&change.path);
    let has_before: bool = !matches!(change.kind, ChangeKind::Added | ChangeKind::Untracked);
    let versions: [Option<Version>; 2] = match source {
        DiffSource::Worktree => {
            // a repository without any commit has no head
            let head: Option<ObjectId> = repo.head_id().ok().map(gix::Id::detach).filter(|_| has_before);
            [head.map(|head| committed(head, old_path)).transpose()?.flatten(), Version::on_disk(workdir, &change.path)]
        }
        DiffSource::Commit { id, parent } => {
            let parent: Option<ObjectId> = parent.filter(|_| has_before);
            [parent.map(|parent| committed(parent, old_path)).transpose()?.flatten(), committed(*id, &change.path)?]
        }
    };
    if versions == [None, None] { bail!("This file is not there anymore"); }
    Ok(versions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_pointers_lead_to_a_file() {
        let id: String = "0123456789abcdef".repeat(4);
        let pointer = |id: &str| format!("version https://git-lfs.github.com/spec/v1\noid sha256:{id}\nsize 12\n").into_bytes();
        assert_eq!(pointer_target(&pointer(&id)), Some((id.as_str(), 12)));
        assert_eq!(pointer_target(&pointer(&"../".repeat(21))), None);
        assert_eq!(pointer_target(&pointer("..")), None);
        assert_eq!(pointer_target(b"\x89PNG"), None);
    }
}
