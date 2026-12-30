//! Annotated tags: the ones that keep a message, an author and a date of their own.

use super::command;
use super::details::Person;
use anyhow::Result;
use gix::ObjectId;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub tag: String,
    /// Old tags can have nobody.
    pub tagger: Option<Person>,
    pub message: String,
}

/// Names a commit. Without any message, the tag is only a name.
pub fn create(workdir: &Path, name: &str, message: &str, commit: &str) -> Result<()> {
    if message.is_empty() {
        return command::run(workdir, &["tag", "--no-sign", "--", name, commit]).map(drop);
    }
    let message: String = format!("--message={message}");
    // a line that starts with # is a part of the message
    command::run(workdir, &["tag", "--annotate", "--cleanup=whitespace", &message, "--", name, commit]).map(drop)
}

/// `object` is the one of the tag, not its commit.
pub fn read(repo: &gix::Repository, name: &str, object: ObjectId) -> Result<Annotation> {
    let tag: gix::Tag<'_> = repo.find_tag(object)?;
    let tag = tag.decode()?;
    let tagger: Option<Person> = tag.tagger()?.map(|tagger| Person {
        name: tagger.name.to_string(),
        email: tagger.email.to_string(),
        time: tagger.seconds(),
    });
    Ok(Annotation { tag: name.to_owned(), tagger, message: tag.message.to_string().trim().to_owned() })
}
