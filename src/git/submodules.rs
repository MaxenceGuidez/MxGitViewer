//! Submodules: repositories inside of this one, which follows a commit of each. Git leaves most of their care to the user.

use super::command;
use crate::logs::Noted as _;
use anyhow::Result;
use gix::ObjectId;
use std::path::Path;

const LIST: &str = ".gitmodules";
/// Commits shown on each side of a change, and the ones before it that both sides have.
const LONGEST: usize = 200;
const CONTEXT: usize = 3;

/// What changed in a submodule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmoduleChange {
    /// It is on another commit, which can be committed here.
    pub is_moved: bool,
    /// Some of its files changed. They can only be committed in there.
    pub is_dirty: bool,
}

struct Submodule {
    path: String,
    /// Commit that this repository follows.
    followed: ObjectId,
    /// Commit that is on the disk.
    current: Option<ObjectId>,
}

/// Submodules that the current commit has. Most repositories have none, and only pay for a look at a file.
fn read(workdir: &Path) -> Result<Vec<Submodule>> {
    let paths: Vec<String> = listed(workdir);
    if paths.is_empty() { return Ok(Vec::new()); }
    let mut args: Vec<&str> = vec!["--literal-pathspecs", "ls-files", "--stage", "-z", "--"];
    args.extend(paths.iter().map(String::as_str));
    let output: Vec<u8> = command::read(workdir, &args)?;
    let output: String = String::from_utf8_lossy(&output).into_owned();
    Ok(output.split('\0').filter_map(|entry| submodule(workdir, entry)).collect())
}

/// Reads `160000 <id> 0\t<path>`. The other modes are files.
fn submodule(workdir: &Path, entry: &str) -> Option<Submodule> {
    let (id, path): (&str, &str) = entry.strip_prefix("160000 ")?.split_once(" 0\t")?;
    let folder: std::path::PathBuf = workdir.join(path);
    let current: Option<ObjectId> = folder
        .join(".git")
        .exists()
        .then(|| gix::open(&folder).ok()?.head_id().ok().map(gix::Id::detach))
        .flatten();
    Some(Submodule { path: path.to_owned(), followed: ObjectId::from_hex(id.as_bytes()).ok()?, current })
}

/// Paths of the file that lists the submodules. It can have some that are gone.
pub(super) fn listed(workdir: &Path) -> Vec<String> {
    let Ok(content) = std::fs::read(workdir.join(LIST)) else { return Vec::new() };
    let Ok(config) = gix::config::File::try_from(String::from_utf8_lossy(&content).as_ref()) else { return Vec::new() };
    let sections = config.sections_by_name("submodule").into_iter().flatten();
    // the ones that are not downloaded unless somebody asks for them
    let wanted = sections.filter(|section| section.value("update").is_none_or(|update| update != "none"));
    wanted.filter_map(|section| section.value("path")).map(|path| path.to_string()).collect()
}

/// Submodules whose folder is still empty, as they are after a clone.
pub fn missing(workdir: &Path) -> Vec<String> {
    let all: Vec<Submodule> = read(workdir).noted("Cannot read the submodules").unwrap_or_default();
    all.into_iter().map(|module| module.path).filter(|path| !workdir.join(path).join(".git").exists()).collect()
}

/// Brings the files of the submodules, and of the ones inside of them.
pub fn download(workdir: &Path, paths: &[String]) -> Result<()> {
    let mut args: Vec<&str> = vec!["submodule", "update", "--init", "--recursive", "--"];
    args.extend(paths.iter().map(String::as_str));
    command::run(workdir, &args).map(drop)
}

/// Puts submodules back on the commit that this repository follows. Git keeps the files that changed in there, and
/// refuses when it cannot.
pub fn put_back(workdir: &Path, paths: &[String]) -> Result<()> {
    if paths.is_empty() { return Ok(()); }
    download(workdir, paths)
}

/// Runs what can move the branch, then moves along the submodules that were on the commit it followed.
///
/// Git leaves them where they were: they look changed, and the next commit would bring the old versions back.
pub fn moving_along<T>(workdir: &Path, job: impl FnOnce() -> Result<T>) -> Result<T> {
    let before: Vec<Submodule> = read(workdir).noted("Cannot read the submodules").unwrap_or_default();
    let result: T = job()?;
    let was_level = |path: &str| before.iter().any(|old| old.path == path && old.current == Some(old.followed));
    if before.is_empty() { return Ok(result); }
    let late: Vec<String> = read(workdir)
        .noted("Cannot read the submodules")
        .unwrap_or_default()
        .into_iter()
        .filter(|module| module.current.is_some_and(|current| current != module.followed) && was_level(&module.path))
        .map(|module| module.path)
        .collect();
    // the changes show the ones that stay behind
    let _ = put_back(workdir, &late).noted("Cannot move the submodules along");
    Ok(result)
}

/// Commits that a submodule leaves and the ones it goes to, one on each line, the latest first. `None` when it does not
/// have them. `before` and `after` are what `git diff` tells about each side.
pub fn commits(module: &Path, before: Option<&str>, after: Option<&str>) -> Option<[Option<String>; 2]> {
    let id = |side: Option<&str>| -> Option<String> {
        let id: &str = side?.trim().strip_prefix("Subproject commit ")?;
        Some(id.trim_end_matches("-dirty").to_owned())
    };
    // git would answer about the repository around it
    if !module.join(".git").exists() { return None; }
    let read = |args: &[&str]| -> Option<String> {
        command::read(module, args).ok().map(|output| String::from_utf8_lossy(&output).into_owned())
    };
    let log = |range: &str, count: usize| -> Option<String> {
        read(&["log", "--no-show-signature", "--format=%h  %s", "--no-decorate", &format!("--max-count={count}"), range, "--"])
    };
    let ids: [Option<String>; 2] = [id(before), id(after)];
    let base: Option<String> = match &ids {
        [Some(before), Some(after)] => read(&["merge-base", before, after]).map(|base| base.trim().to_owned()),
        _ => None,
    };
    let shared: String = base.as_ref().map_or(Some(String::new()), |base| log(base, CONTEXT))?;
    let mut sides: [Option<String>; 2] = [None, None];
    for (side, id) in sides.iter_mut().zip(&ids) {
        let Some(id) = id else { continue };
        let range: String = base.as_ref().map_or_else(|| id.clone(), |base| format!("{base}..{id}"));
        *side = Some(log(&range, LONGEST)? + &shared);
    }
    Some(sides.map(|side| side.map(|side| side.trim_end().to_owned())))
}
