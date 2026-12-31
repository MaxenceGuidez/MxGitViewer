//! Changes to the files of the working tree, always at the request of the user.

pub mod properties;
pub mod search;
pub mod shell;
pub mod text;

use crate::git::command;
use crate::settings::CopyNames;
use anyhow::{Context as _, Result, bail, ensure};
use std::path::{Component, Path, PathBuf};

const RESERVED_NAMES: [&str; 4] = ["con", "prn", "aux", "nul"];
/// Copies of a same file that are recognized by their number.
const MAX_COPIES: u32 = 999;

/// Fails with the reason why a file cannot have this name.
pub fn check_name(name: &str) -> Result<()> {
    ensure!(!name.is_empty(), "A name cannot be empty");
    ensure!(!name.chars().all(|character| character == '.'), "\"{name}\" is not a name");
    if let Some(character) = name.chars().find(|character| "<>:\"/\\|?*".contains(*character) || character.is_control()) {
        bail!("A name cannot contain {character:?}");
    }
    ensure!(!name.ends_with(['.', ' ']), "A name cannot end with a dot or a space");
    let stem: String = name.split('.').next().unwrap_or_default().trim_end().to_lowercase();
    let is_port: bool = ["com", "lpt"].iter().any(|port| {
        stem.strip_prefix(port).is_some_and(|number| number.len() == 1 && number.as_bytes()[0].is_ascii_digit())
    });
    ensure!(!is_port && !RESERVED_NAMES.contains(&stem.as_str()), "\"{name}\" is reserved by Windows");
    ensure!(!name.eq_ignore_ascii_case(".git"), "\".git\" is reserved by Git");
    Ok(())
}

/// Path of a new file, given by a name or by a path like `folder/name`.
fn new_path(directory: &str, name: &str) -> Result<String> {
    let parts: Vec<&str> = name.trim().split(['/', '\\']).collect();
    parts.iter().try_for_each(|part| check_name(part))?;
    Ok(format!("{directory}{}", parts.join("/")))
}

/// Creates an empty file and the folders it needs. Returns its path from the root.
///
/// Directories are given with a trailing slash, the root is empty.
pub fn create_file(workdir: &Path, directory: &str, name: &str) -> Result<String> {
    let path: String = new_path(directory, name)?;
    let file: PathBuf = workdir.join(&path);
    ensure!(!file.exists(), "{path} already exists");
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("Cannot create the folder of {path}"))?;
    }
    std::fs::File::create_new(&file).with_context(|| format!("Cannot create {path}"))?;
    Ok(path)
}

/// Creates a folder. Returns its path from the root, with a trailing slash.
pub fn create_folder(workdir: &Path, directory: &str, name: &str) -> Result<String> {
    let path: String = new_path(directory, name)?;
    ensure!(!workdir.join(&path).exists(), "{path} already exists");
    std::fs::create_dir_all(workdir.join(&path)).with_context(|| format!("Cannot create {path}"))?;
    Ok(format!("{path}/"))
}

/// Gives another name to a file or a folder. Returns its new path.
pub fn rename(workdir: &Path, path: &str, name: &str) -> Result<String> {
    check_name(name)?;
    let (bare, slash): (&str, &str) = path.strip_suffix('/').map_or((path, ""), |bare| (bare, "/"));
    let directory: &str = bare.rfind('/').map_or("", |end| &bare[..=end]);
    let target: String = format!("{directory}{name}");
    if target == bare { return Ok(path.to_owned()); }
    // only the case of its letters changes, so it is the same file
    let is_same_file: bool = target.to_lowercase() == bare.to_lowercase();
    ensure!(is_same_file || !workdir.join(&target).exists(), "{target} already exists");
    move_inside(workdir, bare, &target)?;
    Ok(format!("{target}{slash}"))
}

/// Git follows what it knows about, so that the commit has a renamed file instead of a new one.
fn move_inside(workdir: &Path, from: &str, to: &str) -> Result<()> {
    let is_repository: bool = workdir.join(".git").exists();
    if is_repository && command::run(workdir, &["mv", "--", from, to]).is_ok() { return Ok(()); }
    std::fs::rename(workdir.join(from), workdir.join(to)).with_context(|| format!("Cannot move {from}"))
}

/// Where a pasted file went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pasted {
    pub path: String,
    /// Where it was, when it was moved from somewhere else in the working tree.
    pub from: Option<String>,
}

/// Fails with the reason why something cannot go into a folder.
pub fn check_paste(source: &Path, folder: &Path, is_move: bool) -> Result<()> {
    let name: String = source.file_name().context("A whole drive cannot go into a folder")?.to_string_lossy().into_owned();
    ensure!(!is_inside(folder, source), "{name} cannot go into itself");
    ensure!(!(is_move && source.parent().is_some_and(|parent| is_same(parent, folder))), "{name} already is in this folder");
    Ok(())
}

/// Path of a file from the root of the working tree, or its whole path when it is somewhere else.
pub fn path_in(workdir: &Path, path: &Path) -> String {
    if path != workdir && is_inside(path, workdir) {
        let parts: Vec<String> =
            path.iter().skip(workdir.iter().count()).map(|part| part.to_string_lossy().into_owned()).collect();
        return parts.join("/");
    }
    path.to_string_lossy().replace('\\', "/")
}

/// Copies files and folders into a directory, or moves them. Nothing there is ever replaced.
pub fn paste(workdir: &Path, sources: &[PathBuf], directory: &str, is_move: bool, names: CopyNames) -> Result<Vec<Pasted>> {
    let target: PathBuf = workdir.join(directory);
    ensure!(target.is_dir(), "This folder is not there anymore");
    let mut pasted: Vec<Pasted> = Vec::new();
    for source in sources {
        let name: String = source.file_name().context("A whole drive cannot be pasted")?.to_string_lossy().into_owned();
        let is_directory: bool = source.metadata().with_context(|| format!("{name} is not there anymore"))?.is_dir();
        ensure!(!(is_directory && is_inside(&target, source)), "{name} cannot go into itself");
        if is_move && source.parent().is_some_and(|parent| is_same(parent, &target)) { continue; }
        let name: String = free_name(&target, &name, is_directory, names);
        let slash: &str = if is_directory { "/" } else { "" };
        let path: String = format!("{directory}{name}");
        let from: Option<String> = relative_to(workdir, source).filter(|_| is_move);
        match &from {
            Some(from) => move_inside(workdir, from, &path)?,
            None if is_move => move_here(source, &target.join(&name))?,
            None => copy(source, &target.join(&name)).with_context(|| format!("Cannot copy {name}"))?,
        }
        pasted.push(Pasted { path: format!("{path}{slash}"), from: from.map(|from| format!("{from}{slash}")) });
    }
    Ok(pasted)
}

/// Copies files and folders beside themselves, under a name that nothing has yet.
pub fn duplicate(workdir: &Path, paths: &[String], names: CopyNames) -> Result<Vec<Pasted>> {
    let mut made: Vec<Pasted> = Vec::with_capacity(paths.len());
    for path in paths {
        let path: &str = path.trim_end_matches('/');
        let directory: &str = path.rfind('/').map_or("", |end| &path[..=end]);
        made.extend(paste(workdir, &[workdir.join(path)], directory, false, names)?);
    }
    Ok(made)
}

fn normalized(path: &Path) -> String {
    path.components().map(|part: Component<'_>| part.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>().join("/")
}

fn is_same(path: &Path, other: &Path) -> bool {
    normalized(path) == normalized(other)
}

fn is_inside(path: &Path, folder: &Path) -> bool {
    format!("{}/", normalized(path)).starts_with(&format!("{}/", normalized(folder)))
}

fn relative_to(workdir: &Path, path: &Path) -> Option<String> {
    let parts: Vec<String> =
        path.strip_prefix(workdir).ok()?.iter().map(|part| part.to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Name that nothing has yet in a folder. The copy of a copy goes on with its numbers.
fn free_name(folder: &Path, name: &str, is_directory: bool, names: CopyNames) -> String {
    let is_free = |name: &str| !folder.join(name).exists();
    if is_free(name) { return name.to_owned(); }
    // a leading dot starts the name
    let dot: Option<usize> = name.rfind('.').filter(|&dot| dot > 0 && !is_directory);
    let (stem, extension): (&str, &str) = dot.map_or((name, ""), |dot| name.split_at(dot));
    // "report_7" only is a copy when "report" is there too, and a number can look like an extension
    let (stem, extension): (&str, &str) = (1..=MAX_COPIES)
        .map(|rank| names.suffix(rank))
        .flat_map(|suffix| [(stem, extension), (name, "")].map(|(stem, extension)| Some((stem.strip_suffix(&suffix)?, extension))))
        .flatten()
        .find(|(original, extension)| !original.is_empty() && !is_free(&format!("{original}{extension}")))
        .unwrap_or((stem, extension));
    (1..)
        .map(|rank: u32| format!("{stem}{}{extension}", names.suffix(rank)))
        .find(|name| is_free(name))
        .unwrap_or_default()
}

fn copy(source: &Path, target: &Path) -> Result<()> {
    if !source.is_dir() {
        std::fs::copy(source, target)?;
        return Ok(());
    }
    std::fs::create_dir(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry: std::fs::DirEntry = entry?;
        // links to folders can lead back here
        if entry.file_type()?.is_symlink() && entry.path().is_dir() { continue; }
        copy(&entry.path(), &target.join(entry.file_name()))?;
    }
    Ok(())
}

/// Moves something that comes from outside of the working tree, maybe from another drive.
fn move_here(source: &Path, target: &Path) -> Result<()> {
    if std::fs::rename(source, target).is_ok() { return Ok(()); }
    copy(source, target).with_context(|| format!("Cannot move {}", source.display()))?;
    shell::recycle(&[source.to_owned()])
}

/// Moves files to the recycle bin, and removes the folders that they leave empty. Ignores the ones already gone.
pub fn delete_files(workdir: &Path, paths: &[String]) -> Result<()> {
    let files: Vec<PathBuf> = paths
        .iter()
        .map(|path| workdir.join(path.replace('/', std::path::MAIN_SEPARATOR_STR)))
        .filter(|file| file.symlink_metadata().is_ok())
        .collect();
    shell::recycle(&files)?;
    files.iter().for_each(|file| remove_empty_folders(workdir, file));
    Ok(())
}

fn remove_empty_folders(workdir: &Path, deleted: &Path) {
    for folder in deleted.ancestors().skip(1).take_while(|folder| *folder != workdir) {
        // refuses the ones that still have something
        if std::fs::remove_dir(folder).is_err() { return; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_empty_folders_go_with_their_files() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let workdir: &Path = folder.path();
        create_file(workdir, "", "kept/one.txt")?;
        create_folder(workdir, "", "kept/new/deep")?;
        remove_empty_folders(workdir, &workdir.join("kept").join("new").join("deep").join("gone.txt"));
        assert!(workdir.join("kept/one.txt").is_file() && !workdir.join("kept/new").exists());
        std::fs::remove_file(workdir.join("kept/one.txt"))?;
        remove_empty_folders(workdir, &workdir.join("kept").join("one.txt"));
        assert!(workdir.is_dir() && !workdir.join("kept").exists());
        Ok(())
    }

    #[test]
    fn names_that_windows_or_git_refuse_are_told() {
        for name in ["a.rs", ".env", "é t é.txt", "console.log", "common"] {
            assert!(check_name(name).is_ok(), "{name}");
        }
        for name in ["", ".", "..", "a/b", "a\\b", "a:b", "what?", "a.", "a ", "CON", "nul.txt", "com1", ".GIT", "a\tb"] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn files_are_created_in_new_folders_and_never_replaced() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let workdir: &Path = folder.path();
        assert_eq!(create_file(workdir, "", "src/ui/new.rs")?, "src/ui/new.rs");
        std::fs::write(workdir.join("src/ui/new.rs"), "kept")?;
        assert!(create_file(workdir, "src/", "ui/new.rs").is_err());
        assert!(create_file(workdir, "src/", "../out.rs").is_err());
        assert_eq!(create_folder(workdir, "src/", "git")?, "src/git/");
        assert_eq!(std::fs::read_to_string(workdir.join("src/ui/new.rs"))?, "kept");
        Ok(())
    }

    #[test]
    fn renames_keep_what_is_there() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let workdir: &Path = folder.path();
        create_file(workdir, "a/", "one.txt")?;
        create_file(workdir, "a/", "two.txt")?;
        assert!(rename(workdir, "a/one.txt", "two.txt").is_err());
        assert_eq!(rename(workdir, "a/one.txt", "One.txt")?, "a/One.txt");
        assert_eq!(rename(workdir, "a/", "b")?, "b/");
        assert!(workdir.join("b/two.txt").is_file() && !workdir.join("a").exists());
        Ok(())
    }

    #[test]
    fn git_follows_renamed_files() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let workdir: &Path = folder.path();
        command::run(workdir, &["init", "--quiet"])?;
        create_file(workdir, "", "one.txt")?;
        command::run(workdir, &["add", "one.txt"])?;
        rename(workdir, "one.txt", "two.txt")?;
        assert_eq!(command::run(workdir, &["ls-files"])?.trim(), "two.txt");
        Ok(())
    }

    #[test]
    fn dropped_files_are_told_apart() {
        let root: PathBuf = PathBuf::from("a").join("Repo");
        assert_eq!(path_in(&root, &PathBuf::from("A").join("repo").join("src").join("B.rs")), "src/B.rs");
        assert_eq!(path_in(&root, &PathBuf::from("a").join("Repo2").join("b.rs")), "a/Repo2/b.rs");
        let file: PathBuf = root.join("b.rs");
        assert!(check_paste(&file, &root, true).is_err() && check_paste(&file, &root, false).is_ok());
        assert!(check_paste(&root, &root.join("src"), false).is_err());
        assert!(check_paste(&file, &root.join("src"), true).is_ok());
    }

    #[test]
    fn duplicates_stay_beside_what_they_copy() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let workdir: &Path = folder.path();
        create_file(workdir, "", ".env")?;
        create_file(workdir, "a/b/", "one.rs")?;
        std::fs::write(workdir.join("a/b/one.rs"), "fn one() {}")?;
        let paths: [String; 3] = [".env".into(), "a/b/one.rs".into(), "a/b/".into()];
        let names: CopyNames = CopyNames::default();
        let made: Vec<String> = duplicate(workdir, &paths, names)?.into_iter().map(|made| made.path).collect();
        assert_eq!(made, [".env (1)", "a/b/one (1).rs", "a/b (1)/"]);
        assert_eq!(std::fs::read_to_string(workdir.join("a/b (1)/one.rs"))?, "fn one() {}");
        assert_eq!(duplicate(workdir, &paths[1..2], names)?[0].path, "a/b/one (2).rs");
        assert!(duplicate(workdir, &["gone.rs".into()], names).is_err());
        Ok(())
    }

    #[test]
    fn copies_of_copies_go_on_with_their_numbers() -> Result<()> {
        for names in CopyNames::ALL {
            let folder: tempfile::TempDir = tempfile::tempdir()?;
            let workdir: &Path = folder.path();
            let named = |rank: u32| format!("one{}.rs", names.suffix(rank));
            create_file(workdir, "", "one.rs")?;
            for rank in 1..=12 {
                let source: String = if rank == 1 { "one.rs".into() } else { named(rank - 1) };
                assert_eq!(duplicate(workdir, &[source], names)?[0].path, named(rank), "{names:?}");
            }
        }
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        create_file(folder.path(), "", "LICENSE")?;
        create_file(folder.path(), "", "LICENSE.1")?;
        assert_eq!(duplicate(folder.path(), &["LICENSE.1".into()], CopyNames::Dot)?[0].path, "LICENSE.2");
        create_file(folder.path(), "", "log_20.txt")?;
        // it is not the copy of anything
        let made: Vec<Pasted> = duplicate(folder.path(), &["log_20.txt".into()], CopyNames::Underscore)?;
        assert_eq!(made[0].path, "log_20_1.txt");
        Ok(())
    }

    #[test]
    fn pasting_finds_a_free_name() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let names: CopyNames = CopyNames::Word;
        let workdir: &Path = folder.path();
        create_file(workdir, "a/", "one.tar.gz")?;
        create_folder(workdir, "a/", "in.side")?;
        let sources: [PathBuf; 2] = [workdir.join("a").join("one.tar.gz"), workdir.join("a").join("in.side")];
        let paths = |pasted: Vec<Pasted>| pasted.into_iter().map(|pasted| pasted.path).collect::<Vec<String>>();
        assert_eq!(paths(paste(workdir, &sources, "a/", false, names)?), ["a/one.tar - Copy.gz", "a/in.side - Copy/"]);
        assert_eq!(paths(paste(workdir, &sources[..1], "a/", false, names)?), ["a/one.tar - Copy (2).gz"]);
        assert_eq!(paste(workdir, &sources[..1], "a/", true, names)?, []);
        let moved: Vec<Pasted> = paste(workdir, &sources[..1], "", true, names)?;
        assert_eq!(moved, [Pasted { path: "one.tar.gz".into(), from: Some("a/one.tar.gz".into()) }]);
        assert!(paste(workdir, &[workdir.join("a")], "a/in.side/", false, names).is_err());
        Ok(())
    }
}
