//! Servers that a repository knows: reads them from its configuration, adds, changes and removes them.

use super::command;
use anyhow::{Result, bail};
use gix::refs::FullName;
use std::borrow::Cow;
use std::path::Path;

pub const ORIGIN: &str = "origin";
const HIDDEN: &str = "•••";
/// A name this long in the address of a web server is an access token.
const TOKEN_LENGTH: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub address: String,
    /// Set when pushes go somewhere else.
    pub push_address: Option<String>,
}

/// Every remote, the one that new branches and tags are pushed to first.
pub(super) fn read(config: &gix::config::File) -> Vec<Remote> {
    let mut remotes: Vec<Remote> = Vec::new();
    let mut default: Option<String> = None;
    for section in config.sections_by_name("remote").into_iter().flatten() {
        let Some(name) = section.header().subsection_name() else {
            default = section.value("pushDefault").map(|name| name.to_string()).or(default);
            continue;
        };
        let name: String = name.to_string();
        let index: usize = remotes.iter().position(|remote| remote.name == name).unwrap_or_else(|| {
            remotes.push(Remote { name, address: String::new(), push_address: None });
            remotes.len() - 1
        });
        let remote: &mut Remote = &mut remotes[index];
        // the first address is the one that Git reads from
        if let Some(address) = section.values("url").first().filter(|_| remote.address.is_empty()) {
            remote.address = address.to_string();
        }
        if remote.push_address.is_none() {
            remote.push_address = section.values("pushurl").first().map(|address| address.to_string());
        }
    }
    remotes.retain(|remote| !remote.address.is_empty());
    let position_of = |name: &str| remotes.iter().position(|remote| remote.name == name);
    if let Some(first) = default.as_deref().and_then(position_of).or_else(|| position_of(ORIGIN)) {
        remotes[..=first].rotate_right(1);
    }
    remotes
}

/// Tells why a remote cannot have this name.
pub fn check_name(name: &str) -> Result<()> {
    if name.is_empty() { bail!("The remote needs a name"); }
    // its branches are named after it
    let branch: Result<FullName, _> = FullName::try_from(format!("refs/remotes/{name}/branch"));
    if name.starts_with('-') || branch.is_err() {
        bail!("\"{name}\" cannot be the name of a remote: use letters, digits and dashes");
    }
    Ok(())
}

pub fn add(workdir: &Path, name: &str, address: &str) -> Result<()> {
    check_name(name)?;
    command::run(workdir, &["remote", "add", "--", name, address]).map(drop)
}

/// Gives another name or address to a remote. The branches that follow it still do.
pub fn change(workdir: &Path, remote: &Remote, name: &str, address: &str) -> Result<()> {
    check_name(name)?;
    if address != remote.address {
        command::run(workdir, &["remote", "set-url", "--", &remote.name, address])?;
    }
    if name != remote.name {
        command::run(workdir, &["remote", "rename", "--", &remote.name, name])?;
    }
    Ok(())
}

/// Forgets a remote, along with the branches that it was last seen with. The server is left alone.
pub fn remove(workdir: &Path, name: &str) -> Result<()> {
    command::run(workdir, &["remote", "remove", "--", name]).map(drop)
}

/// Address to display, without the password or the token that it can hold.
pub fn shown(address: &str) -> Cow<'_, str> {
    let Some((scheme, rest)) = address.split_once("://") else { return Cow::Borrowed(address) };
    let host: &str = rest.split('/').next().unwrap_or(rest);
    let Some((user, _)) = host.rsplit_once('@') else { return Cow::Borrowed(address) };
    let after: &str = &rest[user.len()..];
    match user.split_once(':') {
        Some((name, _)) => Cow::Owned(format!("{scheme}://{name}:{HIDDEN}{after}")),
        None if scheme.starts_with("http") && user.len() >= TOKEN_LENGTH => Cow::Owned(format!("{scheme}://{HIDDEN}{after}")),
        None => Cow::Borrowed(address),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(config: &str) -> Vec<String> {
        let config: gix::config::File = gix::config::File::try_from(config).unwrap();
        read(&config).into_iter().map(|remote| remote.name).collect()
    }

    #[test]
    fn the_default_remote_comes_first() {
        let (backup, origin): (&str, &str) = ("[remote \"backup\"]\nurl = b\n", "[remote \"origin\"]\nurl = o\n");
        assert_eq!(names(&format!("{backup}[remote \"a/b\"]\nurl = c\n{origin}")), ["origin", "backup", "a/b"]);
        assert_eq!(names(&format!("[remote]\npushDefault = backup\n{origin}{backup}")), ["backup", "origin"]);
        assert_eq!(names(&format!("[remote]\npushDefault = gone\n{backup}")), ["backup"]);
        // left by a tool, without any address
        assert!(names("[remote \"origin\"]\nprune = true\n").is_empty());
    }

    #[test]
    fn a_remote_can_be_in_several_sections() {
        let config: &str = "[remote \"o\"]\nurl = first\nurl = second\n[remote \"o\"]\npushurl = other\nurl = third\n";
        let config: gix::config::File = gix::config::File::try_from(config).unwrap();
        let expected: Remote = Remote { name: "o".into(), address: "first".into(), push_address: Some("other".into()) };
        assert_eq!(read(&config), [expected]);
    }

    #[test]
    fn secrets_are_never_shown() {
        assert_eq!(shown("https://ann:secret@example.com/a.git"), "https://ann:•••@example.com/a.git");
        assert_eq!(shown("https://ann:se@cret@example.com/a.git"), "https://ann:•••@example.com/a.git");
        assert_eq!(shown("https://ghp_0123456789abcdefghij@github.com/a.git"), "https://•••@github.com/a.git");
        for address in ["https://ann@example.com/a@b.git", "git@github.com:owner/a.git", "ssh://git@example.com/a", "C:\\a\\b"] {
            assert_eq!(shown(address), address);
        }
    }
}
