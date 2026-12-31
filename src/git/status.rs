use super::command;
use super::submodules::SubmoduleChange;
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Conflicted,
    Untracked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    /// Repository-relative path with forward slashes.
    pub path: String,
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    /// Set for a repository that this one follows, which has a single commit for Git in place of files.
    pub submodule: Option<SubmoduleChange>,
}

impl FileChange {
    pub fn new(path: impl Into<String>, kind: ChangeKind) -> Self {
        Self { path: path.into(), old_path: None, kind, submodule: None }
    }

    /// Whether a commit can have it. What changed inside of a submodule has to be committed in there.
    pub fn is_committable(&self) -> bool {
        self.kind != ChangeKind::Modified || self.submodule.is_none_or(|submodule| submodule.is_moved)
    }

    pub fn file_name(&self) -> &str {
        split_path(&self.path).1
    }

    pub fn directory(&self) -> &str {
        split_path(&self.path).0
    }

    /// Another repository inside of this one. Git only tells its folder, with a slash at the end.
    pub fn is_repository(&self) -> bool {
        self.path.ends_with('/')
    }

    pub fn all_paths(&self) -> impl Iterator<Item = &String> {
        self.old_path.iter().chain(std::iter::once(&self.path))
    }
}

/// Directory and name of a path. The slash that ends the one of a folder belongs to neither.
pub fn split_path(path: &str) -> (&str, &str) {
    let path: &str = path.trim_end_matches('/');
    path.rsplit_once('/').unwrap_or(("", path))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl Operation {
    pub fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }

    /// Starts a sentence.
    pub fn name(self) -> &'static str {
        match self {
            Self::Merge => "Merge",
            Self::Rebase => "Rebase",
            Self::CherryPick => "Cherry-pick",
            Self::Revert => "Revert",
        }
    }

    fn detect(git_dir: &Path) -> Option<Self> {
        if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
            Some(Self::Rebase)
        } else if git_dir.join("MERGE_HEAD").exists() {
            Some(Self::Merge)
        } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
            Some(Self::CherryPick)
        } else if git_dir.join("REVERT_HEAD").exists() {
            Some(Self::Revert)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub changes: Vec<FileChange>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub operation: Option<Operation>,
    /// Branch being rebased. Git is on none meanwhile.
    pub rebased: Option<String>,
    /// The rebase stopped for the user to change a commit.
    pub is_editing: bool,
    /// Some files are in the index only: they are not listed, yet Git can match them with others.
    pub(super) is_ambiguous: bool,
}

pub fn read(workdir: &Path, git_dir: &Path) -> Result<Status> {
    read_paths(workdir, git_dir, &[])
}

/// Same as [`read`], for these paths and what is under them. Without any, reads everything.
pub(super) fn read_paths(workdir: &Path, git_dir: &Path, paths: &[&str]) -> Result<Status> {
    let mut args: Vec<&str> =
        vec!["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all", "--find-renames", "--"];
    let paths: Vec<String> = paths.iter().map(|path| format!(":(icase,literal){path}")).collect();
    args.extend(paths.iter().map(String::as_str));
    let output: Vec<u8> = command::read(workdir, &args)?;
    let mut status: Status = parse(&output);
    status.operation = Operation::detect(git_dir);
    status.rebased = (status.operation == Some(Operation::Rebase)).then(|| rebased_branch(git_dir)).flatten();
    status.is_editing = super::rewrite::is_editing(git_dir);
    Ok(status)
}

fn rebased_branch(git_dir: &Path) -> Option<String> {
    let name: String = ["rebase-merge", "rebase-apply"]
        .iter()
        .find_map(|folder| std::fs::read_to_string(git_dir.join(folder).join("head-name")).ok())?;
    name.trim_end().strip_prefix("refs/heads/").map(str::to_owned)
}

fn parse(output: &[u8]) -> Status {
    let text: std::borrow::Cow<'_, str> = String::from_utf8_lossy(output);
    let mut status: Status = Status::default();
    let mut records = text.split('\0');
    while let Some(record) = records.next() {
        let Some((tag, rest)) = record.split_once(' ') else { continue };
        match tag {
            "#" => parse_header(rest, &mut status),
            "?" => status.changes.push(FileChange::new(rest, ChangeKind::Untracked)),
            "1" => {
                let mut fields = rest.splitn(8, ' ');
                let codes: &str = fields.next().unwrap_or("..");
                let submodule: Option<SubmoduleChange> = fields.next().and_then(parse_submodule);
                let Some(path) = fields.nth(5) else { continue };
                let Some(kind) = combine(codes) else {
                    status.is_ambiguous = true;
                    continue;
                };
                status.changes.push(FileChange { submodule, ..FileChange::new(path, kind) });
            }
            "2" => {
                let mut fields = rest.splitn(9, ' ');
                let codes: &str = fields.next().unwrap_or("..");
                let submodule: Option<SubmoduleChange> = fields.next().and_then(parse_submodule);
                let score: &str = fields.nth(5).unwrap_or("");
                let Some(path) = fields.next() else { continue };
                let old_path: Option<&str> = records.next();
                let is_copy: bool = score.starts_with('C');
                let kind: ChangeKind = match (is_copy, codes.ends_with('D')) {
                    (_, true) => ChangeKind::Deleted,
                    (true, false) => ChangeKind::Added,
                    (false, false) => ChangeKind::Renamed,
                };
                status.changes.push(FileChange {
                    path: path.to_owned(),
                    old_path: old_path.filter(|_| !is_copy).map(str::to_owned),
                    kind,
                    submodule,
                });
            }
            "u" => {
                let mut fields = rest.splitn(10, ' ').skip(1);
                let submodule: Option<SubmoduleChange> = fields.next().and_then(parse_submodule);
                let Some(path) = fields.nth(7) else { continue };
                status.changes.push(FileChange { submodule, ..FileChange::new(path, ChangeKind::Conflicted) });
            }
            _ => {}
        }
    }
    status.changes.sort_by(|left, right| left.path.cmp(&right.path));
    // removed from the index but still on disk: git reports it twice
    status.changes.dedup_by(|second, first| {
        let is_same: bool = first.path == second.path;
        if is_same {
            first.kind = ChangeKind::Modified;
        }
        is_same
    });
    status
}

/// `N...` for a file, `SCMU` for a submodule, with a point in place of what did not change.
fn parse_submodule(field: &str) -> Option<SubmoduleChange> {
    let flags: &str = field.strip_prefix('S')?;
    Some(SubmoduleChange { is_moved: flags.starts_with('C'), is_dirty: flags.contains(['M', 'U']) })
}

fn parse_header(header: &str, status: &mut Status) {
    if let Some(upstream) = header.strip_prefix("branch.upstream ") {
        status.upstream = Some(upstream.to_owned());
    } else if let Some(counts) = header.strip_prefix("branch.ab ") {
        let mut counts = counts.split(' ').map(|count| count[1..].parse::<u32>().unwrap_or(0));
        status.ahead = counts.next().unwrap_or(0);
        status.behind = counts.next().unwrap_or(0);
    }
}

/// Merges index and worktree codes into one change relative to HEAD.
fn combine(codes: &str) -> Option<ChangeKind> {
    let mut codes = codes.chars();
    let (index, worktree) = (codes.next()?, codes.next()?);
    match (index, worktree) {
        ('A', 'D') => None,
        ('A', _) | (_, 'A') => Some(ChangeKind::Added),
        ('D', _) | (_, 'D') => Some(ChangeKind::Deleted),
        _ => Some(ChangeKind::Modified),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_record_type() {
        let output: &str = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0\
            1 .M N... 100644 100644 100644 aa bb src/my file.rs\0\
            1 A. N... 000000 100644 100644 aa bb new.rs\0\
            1 .M SC.. 160000 160000 160000 aa bb vendor/moved\0\
            1 .M S.MU 160000 160000 160000 aa bb vendor/touched\0\
            1 .D N... 100644 100644 000000 aa bb gone.rs\0\
            2 R. N... 100644 100644 100644 aa bb R100 after.rs\0before.rs\0\
            u UU N... 100644 100644 100644 100644 aa bb cc conflict.rs\0\
            ? notes.txt\0";
        let status: Status = parse(output.as_bytes());
        assert_eq!((status.ahead, status.behind), (2, 3));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        let changes: Vec<(&str, Option<&str>, ChangeKind)> = status
            .changes
            .iter()
            .map(|change| (change.path.as_str(), change.old_path.as_deref(), change.kind))
            .collect();
        assert_eq!(
            changes,
            [
                ("after.rs", Some("before.rs"), ChangeKind::Renamed),
                ("conflict.rs", None, ChangeKind::Conflicted),
                ("gone.rs", None, ChangeKind::Deleted),
                ("new.rs", None, ChangeKind::Added),
                ("notes.txt", None, ChangeKind::Untracked),
                ("src/my file.rs", None, ChangeKind::Modified),
                ("vendor/moved", None, ChangeKind::Modified),
                ("vendor/touched", None, ChangeKind::Modified),
            ]
        );
        let modules: Vec<Option<SubmoduleChange>> = status.changes[5..].iter().map(|change| change.submodule).collect();
        let module = |is_moved: bool, is_dirty: bool| Some(SubmoduleChange { is_moved, is_dirty });
        assert_eq!(modules, [None, module(true, false), module(false, true)]);
        assert_eq!(status.changes.iter().filter(|change| !change.is_committable()).count(), 1);
    }
}
